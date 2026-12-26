//! Interactive 3D viewport for egui: shows the GPU-rendered [`Scene`] and
//! turns mouse input into camera movements and picking rays.
//!
//! It depends only on `egui` and `egui-wgpu`, not on a windowing system, so
//! the same widget runs in the desktop app (`eframe` native) and in a web
//! page (`eframe` on WebAssembly, see the `web-viewer` crate).

mod cube;

use egui::{Event, PointerButton, Pos2, Rect, Sense, pos2, vec2};
use egui_wgpu::wgpu;
use geometry::Mesh;
use geometry::glam::DVec3;
use render::{LayerMesh, OrbitCamera, PreparedLayer, Projection, Scene, SceneStyle, ViewPreset};

pub use geometry::pick::PickRay;
pub use render;

const ORBIT_SPEED: f32 = 0.008; // radians per point
const ZOOM_SPEED: f32 = 0.0015; // per scrolled point

/// What the mouse is doing on the viewport.
#[derive(Debug, Clone, Copy, Default)]
pub struct ViewportResponse {
    /// The model area was clicked: the ray under the pointer.
    pub click: Option<PickRay>,
    /// The pointer is over the viewport and not moving the camera: the ray
    /// under it, given on every frame.
    pub hover: Option<PickRay>,
    /// Shift is held down, or was at the click.
    pub shift: bool,
}

pub struct Viewport {
    scene: Scene,
    camera: OrbitCamera,
    texture_id: Option<egui::TextureId>,
    rendered_size: [u32; 2],
    /// Where the viewport was last shown.
    rect: Rect,
    /// The left button gives points instead of moving the camera.
    drawing: bool,
    /// The button is held down since it gave a point.
    drawn_drag: bool,
    dirty: bool,
}

impl Viewport {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            scene: Scene::new(device),
            camera: OrbitCamera::default(),
            texture_id: None,
            rendered_size: [0, 0],
            rect: Rect::ZERO,
            drawing: false,
            drawn_drag: false,
            dirty: true,
        }
    }

    /// Replaces the displayed geometry; `fit` also frames the camera on it.
    pub fn set_layers(&mut self, device: &wgpu::Device, layers: &[LayerMesh<'_>], fit: bool) {
        let prepared: Vec<PreparedLayer> = layers.iter().map(PreparedLayer::new).collect();
        self.set_prepared(device, &prepared, fit);
    }

    /// The same with layers prepared in another thread, not to stop the
    /// interface on large models.
    pub fn set_prepared(&mut self, device: &wgpu::Device, layers: &[PreparedLayer], fit: bool) {
        self.scene.set_prepared(device, layers);
        if fit {
            self.fit();
        }
        self.dirty = true;
    }

    /// Highlights picked triangles (`None` clears the highlight).
    pub fn set_selection(&mut self, device: &wgpu::Device, mesh: Option<&Mesh>) {
        self.scene.set_selection(device, mesh);
        self.dirty = true;
    }

    /// Shows a shape that is not in the model yet, in place of the selection.
    pub fn set_preview(&mut self, device: &wgpu::Device, mesh: &Mesh) {
        self.scene.set_preview(device, mesh);
        self.dirty = true;
    }

    /// Highlights lines on the model as selected; an empty slice clears them.
    pub fn set_selection_lines(&mut self, device: &wgpu::Device, segments: &[[DVec3; 2]]) {
        self.scene.set_selection_lines(device, segments);
        self.dirty = true;
    }

    /// Lightly highlights what is under the mouse: triangles, and lines on
    /// the model.
    pub fn set_hover(
        &mut self,
        device: &wgpu::Device,
        mesh: Option<&Mesh>,
        segments: &[[DVec3; 2]],
    ) {
        self.scene.set_hover(device, mesh, segments);
        self.dirty = true;
    }

    /// Where a point of the world appears on the screen (possibly beside the
    /// viewport), as it was last shown; `None` behind the viewer.
    pub fn project(&self, point: DVec3) -> Option<Pos2> {
        let size = self.rect.size();
        let [x, y] = self.scene.project(&self.camera, size.into(), point)?;
        Some(self.rect.min + vec2(x, y))
    }

    /// Where the viewport was last shown.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// The ray under a point of the screen, as the viewport was last shown.
    pub fn ray_at(&self, pos: Pos2) -> PickRay {
        let (rect, camera) = (self.rect, &self.camera);
        let (origin, direction) =
            self.scene
                .pick_ray(camera, rect.size().into(), (pos - rect.min).into());
        let direction = direction.as_dvec3().normalize_or_zero();
        let height = f64::from(rect.height().max(1.0));
        let (point_size, point_growth) = match camera.projection {
            Projection::Orthographic => (f64::from(camera.view_height()) / height, 0.0),
            Projection::Perspective => {
                // The view is flat: depth is measured along its axis.
                let depth = direction.dot(camera.forward().as_dvec3());
                let half_view = (f64::from(camera.fov_y) * 0.5).tan();
                (0.0, 2.0 * half_view / height * depth)
            }
        };
        PickRay {
            origin: origin.as_dvec3(),
            direction,
            point_size,
            point_growth,
        }
    }

    pub fn clear(&mut self, device: &wgpu::Device) {
        self.scene.clear_mesh(device);
        self.dirty = true;
    }

    pub fn fit(&mut self) {
        if let Some((min, max)) = self.scene.bounds() {
            self.camera.fit(min, max);
            // It fills the height: a narrow view must be farther.
            let size = self.rect.size();
            if size.x > 0.0 && size.x < size.y {
                self.camera.zoom(size.y / size.x);
            }
        } else {
            self.camera = OrbitCamera::default();
        }
        self.dirty = true;
    }

    pub fn set_view(&mut self, preset: ViewPreset) {
        self.camera.set_view(preset);
        self.dirty = true;
    }

    /// Looks at a point from a direction, given from the point towards the
    /// viewer. With a `radius`, what is that near the point fills the view.
    pub fn look_from(&mut self, direction: DVec3, target: DVec3, radius: Option<f64>) {
        let radius = radius.map(|r| r as f32);
        self.camera
            .look_from(direction.as_vec3(), target.as_vec3(), radius);
        self.dirty = true;
    }

    /// Turns the view around the point looked at; the angles are in radians.
    pub fn orbit(&mut self, yaw: f32, pitch: f32) {
        self.camera.orbit(yaw, pitch);
        self.dirty = true;
    }

    pub fn camera(&self) -> &OrbitCamera {
        &self.camera
    }

    /// A cube that shows how the view is turned and changes it, as a square
    /// widget with this side.
    pub fn view_cube(&mut self, ui: &mut egui::Ui, side: f32) {
        self.dirty |= cube::view_cube(ui, &mut self.camera, side);
    }

    /// While drawing, the left button does not move the camera: pressing it,
    /// dragging and releasing it gives two clicks, one at each end.
    pub fn set_drawing(&mut self, drawing: bool) {
        self.drawing = drawing;
    }

    pub fn projection(&self) -> Projection {
        self.camera.projection
    }

    pub fn set_projection(&mut self, projection: Projection) {
        self.camera.projection = projection;
        self.dirty = true;
    }

    pub fn style(&self) -> SceneStyle {
        *self.scene.style()
    }

    pub fn set_style(&mut self, style: SceneStyle) {
        self.scene.set_style(style);
        self.dirty = true;
    }

    /// Shows the scene and handles the mouse; returns the rays under the
    /// pointer, for picking.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        render_state: &egui_wgpu::RenderState,
    ) -> ViewportResponse {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        self.rect = rect;
        let drawn = self.follow_drawing(ui, &response);
        self.handle_input(ui, &response, rect);
        let picked = ViewportResponse {
            click: response
                .clicked_by(PointerButton::Primary)
                .then(|| response.interact_pointer_pos())
                .flatten()
                .or(drawn)
                .map(|pos| self.ray_at(pos)),
            hover: response
                .hover_pos()
                .filter(|_| !response.dragged() || self.drawn_drag)
                .map(|pos| self.ray_at(pos)),
            shift: ui.input(|i| shift_at_click(&i.events).unwrap_or(i.modifiers.shift)),
        };

        let ppp = ui.ctx().pixels_per_point();
        // A larger texture cannot be created: the image is stretched instead.
        let limit = render_state.device.limits().max_texture_dimension_2d;
        let size = [
            ((rect.width() * ppp).round() as u32).min(limit),
            ((rect.height() * ppp).round() as u32).min(limit),
        ];
        if size[0] == 0 || size[1] == 0 {
            return picked;
        }
        self.scene.set_pixels_per_point(ppp);

        // The scene is re-rendered only when something changed; otherwise
        // egui keeps showing the previous image.
        if self.dirty || size != self.rendered_size {
            let recreated = self.scene.render(
                &render_state.device,
                &render_state.queue,
                &self.camera,
                size,
            );
            if recreated || self.texture_id.is_none() {
                self.register_texture(render_state);
            }
            self.rendered_size = size;
            self.dirty = false;
        }

        if let Some(id) = self.texture_id {
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().image(id, rect, uv, egui::Color32::WHITE);
        }
        picked
    }

    fn register_texture(&mut self, render_state: &egui_wgpu::RenderState) {
        let Some(view) = self.scene.output_view() else {
            return;
        };
        let mut renderer = render_state.renderer.write();
        match self.texture_id {
            Some(id) => renderer.update_egui_texture_from_wgpu_texture(
                &render_state.device,
                view,
                wgpu::FilterMode::Linear,
                id,
            ),
            None => {
                self.texture_id = Some(renderer.register_native_texture(
                    &render_state.device,
                    view,
                    wgpu::FilterMode::Linear,
                ));
            }
        }
    }

    /// The points given by a drag while drawing: where it begins, and then
    /// where it ends.
    fn follow_drawing(&mut self, ui: &egui::Ui, response: &egui::Response) -> Option<Pos2> {
        let (origin, shift) = ui.input(|i| (i.pointer.press_origin(), i.modifiers.shift));
        if self.drawing && !shift && response.drag_started_by(PointerButton::Primary) {
            self.drawn_drag = true;
            return origin;
        }
        if self.drawn_drag && !response.dragged() {
            self.drawn_drag = false;
            return response
                .interact_pointer_pos()
                .filter(|_| self.drawing && response.drag_stopped());
        }
        None
    }

    fn handle_input(&mut self, ui: &egui::Ui, response: &egui::Response, rect: Rect) {
        let delta = response.drag_delta();
        let shift = ui.input(|i| i.modifiers.shift);

        let panning = response.dragged_by(PointerButton::Secondary)
            || response.dragged_by(PointerButton::Middle)
            || (shift && response.dragged_by(PointerButton::Primary));
        if panning {
            self.camera.pan(delta.x, delta.y, rect.height());
            self.dirty = true;
        } else if response.dragged_by(PointerButton::Primary) && !self.drawn_drag {
            self.camera
                .orbit(-delta.x * ORBIT_SPEED, delta.y * ORBIT_SPEED);
            self.dirty = true;
        }

        if response.hovered() {
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            if scroll != 0.0 || pinch != 1.0 {
                self.camera.zoom((-scroll * ZOOM_SPEED).exp() / pinch);
                self.dirty = true;
            }
        }

        if response.double_clicked() && !self.drawing {
            self.fit();
        }
    }
}

/// Whether Shift was held down when the left button was pressed or released:
/// by the end of the frame, a quick hand has already let it go.
fn shift_at_click(events: &[Event]) -> Option<bool> {
    let clicks = events.iter().filter_map(|event| match event {
        Event::PointerButton {
            button: PointerButton::Primary,
            modifiers,
            ..
        } => Some(modifiers.shift),
        _ => None,
    });
    clicks.reduce(|a, b| a || b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Modifiers;

    #[test]
    fn shift_counts_at_the_click() {
        let button = |pressed: bool, modifiers: Modifiers| Event::PointerButton {
            pos: Pos2::ZERO,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        };
        let click = |modifiers| [button(true, modifiers), button(false, modifiers)];
        assert_eq!(shift_at_click(&[]), None);
        assert_eq!(shift_at_click(&click(Modifiers::NONE)), Some(false));
        assert_eq!(shift_at_click(&click(Modifiers::SHIFT)), Some(true));
        // Let go together with the button.
        let quick = [
            button(true, Modifiers::SHIFT),
            button(false, Modifiers::NONE),
        ];
        assert_eq!(shift_at_click(&quick), Some(true));
    }
}
