//! Tools that change the model in the 3D view by editing the code: one module
//! per tool, behind the [`Tool`] trait, and the engine that runs them.
//!
//! A tool never changes anything itself. It shows its settings and handles,
//! says how the selected object would move, and gives the edits of the code
//! ([`Change`]), always made by `scad_syntax::edit`. The application applies
//! them to the editor as one undo step and evaluates the code again.
//!
//! To add a tool, write a module with a type that implements [`Tool`] and add
//! it to [`all`]. See `docs/dm-4-review.md`.

mod combine;
mod delete;
mod drawing;
#[cfg(test)]
mod drawing_tests;
mod duplicate;
mod extrude;
#[cfg(test)]
mod extrude_tests;
mod fillet;
mod gizmo;
mod insert;
mod math;
mod mirror;
mod move_tool;
mod object;
mod outline;
mod push_pull;
#[cfg(test)]
mod push_pull_tests;
mod rotate;
mod scale;
mod sketch;
#[cfg(test)]
mod tests;

use std::path::Path;

use eframe::egui::{self, Color32, DragValue, Key, Modifiers, Stroke};
use geometry::Mesh;
use geometry::csg::SourceRef;
use geometry::glam::{DMat4, DVec3};
use geometry::pick::PickRay;
use render::wgpu;
use scad_syntax::TextRange;
use scad_syntax::edit::{
    TextEdit, Transform, last_statement, map_range, statement_after, statement_around,
    transform_statement,
};
use viewer::{Viewport, ViewportResponse};

use crate::elements::{PickMode, Picked};
use crate::icons::Icon;
use crate::look::{self, action};
use crate::selection::{Provenance, Selection};
use gizmo::{AXIS_COLORS, Drag, Gizmo, GizmoEvent, Handle, HandleKind};
use object::{Axes, Frame, Object};

/// The tools, in the order of the ribbon: those of a group are together.
fn all() -> Vec<Box<dyn Tool>> {
    vec![
        Box::new(insert::Insert::of(insert::Kind::Cube)),
        Box::new(insert::Insert::of(insert::Kind::Cylinder)),
        Box::new(insert::Insert::of(insert::Kind::Sphere)),
        Box::new(sketch::Sketch::default()),
        Box::new(drawing::EditDrawing::default()),
        Box::new(extrude::Extrude::default()),
        Box::new(push_pull::PushPull::default()),
        Box::new(fillet::Fillet::default()),
        Box::new(combine::Combine::default()),
        Box::new(delete::Delete),
        Box::new(move_tool::Move::default()),
        Box::new(rotate::Rotate::default()),
        Box::new(scale::Scale::default()),
        Box::new(mirror::Mirror::default()),
        Box::new(duplicate::Duplicate::default()),
    ]
}

/// The groups of the ribbon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    Solids,
    Sketch,
    Modify,
    Transform,
}

impl Group {
    fn label(self) -> &'static str {
        match self {
            Self::Solids => "Solids",
            Self::Sketch => "Sketch",
            Self::Modify => "Modify",
            Self::Transform => "Transform",
        }
    }
}

/// What a tool works on. The errors say why there is no such object, for the
/// user.
struct Target<'a> {
    object: &'a Result<Object, String>,
    /// The object selected with Shift.
    second: &'a Result<Object, String>,
    /// The selected faces or edges, for the tools whose clicks select them.
    elements: Option<Picked<'a>>,
    /// The code the model was made from.
    code: Option<Code<'a>>,
}

/// The evaluated code, for the tools that look for more than the selected
/// object.
#[derive(Clone, Copy)]
struct Code<'a> {
    /// The open file.
    path: &'a Path,
    text: &'a str,
    model: &'a Mesh,
    provenance: &'a Provenance,
}

const FLAT: &str = "The model is a 2D drawing: extrude it first.";

impl<'a> Target<'a> {
    /// The error is for the tools that work on solids only, when the model is a
    /// 2D drawing: OpenSCAD does not mix the two.
    fn solid(&self) -> Result<(), String> {
        match &self.code {
            Some(code) if code.provenance.is_flat() => Err(FLAT.into()),
            _ => Ok(()),
        }
    }

    fn object(&self) -> Result<&'a Object, String> {
        self.object.as_ref().map_err(Clone::clone)
    }

    fn second(&self) -> Result<&'a Object, String> {
        self.second.as_ref().map_err(Clone::clone)
    }
}

/// How the model would look, shown before the code changes.
#[derive(Debug, Clone, PartialEq)]
enum Preview {
    /// The copies of the selected object, moved by these matrices.
    Object(Vec<DMat4>),
    /// Something else, shown in place of the highlight of the selection.
    Mesh(Mesh),
}

/// An edit of the code, not applied yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub edits: Vec<TextEdit>,
    pub follow: Follow,
    /// How many copies of the object change.
    pub copies: usize,
    /// For the status bar, once done.
    pub done: String,
}

/// What is selected after a change. The ranges are of statements in the text
/// before it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Follow {
    /// The same statement.
    Statement(TextRange),
    /// The call written around the statement.
    Around(TextRange),
    /// The object written after the statement.
    Next(TextRange),
    /// The object written after the statement: its face that continues the
    /// selected one, which has moved by this much in the model.
    Beside {
        statement: TextRange,
        moved: DVec3,
    },
    /// The last object of the file.
    Last,
    Nothing,
}

impl Follow {
    /// The statement to select in the text after the change.
    pub fn find(self, new_text: &str, edits: &[TextEdit]) -> Option<TextRange> {
        match self {
            Self::Statement(range) => map_range(range, edits),
            Self::Around(range) => statement_around(new_text, map_range(range, edits)?),
            Self::Next(range)
            | Self::Beside {
                statement: range, ..
            } => statement_after(new_text, map_range(range, edits)?),
            Self::Last => last_statement(new_text),
            Self::Nothing => None,
        }
    }

    /// How far the selected face goes, when it continues on a new object.
    pub fn moved(self) -> Option<DVec3> {
        match self {
            Self::Beside { moved, .. } => Some(moved),
            _ => None,
        }
    }
}

/// What the mouse does over the 3D view while a tool is in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mouse {
    /// Clicks select what the tool works on.
    Select,
    /// Clicks and drags of the left button give points to the tool.
    Draw,
    /// Clicks do nothing.
    Look,
}

/// The mouse over the 3D view, for the tools that need more than handles.
struct Pointer<'a> {
    hover: Option<PickRay>,
    click: Option<PickRay>,
    /// Ctrl is held down: smaller steps.
    fine: bool,
    model: Option<&'a Mesh>,
}

/// A point of view.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    /// From the point looked at towards the viewer.
    from: DVec3,
    at: DVec3,
    /// What must fill the view around the point; `None` keeps the distance.
    radius: Option<f64>,
}

trait Tool {
    /// Name on the ribbon.
    fn label(&self) -> &'static str;

    fn icon(&self) -> Icon;

    fn group(&self) -> Group;

    /// What it does, in a sentence.
    fn hint(&self) -> &'static str;

    /// Key that starts it.
    fn key(&self) -> Option<Key> {
        None
    }

    /// What clicks select while the tool is in use.
    fn pick_mode(&self) -> PickMode {
        PickMode::Code
    }

    /// How many faces or edges can be selected together with Shift.
    fn most_elements(&self) -> usize {
        2
    }

    /// Whether choosing the tool already does everything, without a panel.
    fn runs_at_once(&self) -> bool {
        false
    }

    /// Whether the tool is left after it has changed the code.
    fn ends_when_done(&self) -> bool {
        false
    }

    /// The error says why the tool cannot be used on this selection.
    fn availability(&self, target: &Target<'_>) -> Result<(), String> {
        target.object().map(|_| ())
    }

    /// Forgets the numbers of a change that was made or cancelled.
    fn reset(&mut self) {}

    /// The settings. Returns whether to change the code now.
    fn panel(&mut self, _ui: &mut egui::Ui, _target: &Target<'_>) -> bool {
        false
    }

    fn handles(&self, _target: &Target<'_>) -> Vec<Handle> {
        Vec::new()
    }

    /// A handle (its index in [`Self::handles`]) is being dragged; when it is
    /// released the code is changed. A click is a drag that goes nowhere.
    fn drag(&mut self, _handle: usize, _drag: &Drag, _target: &Target<'_>) {}

    fn preview(&self, _target: &Target<'_>) -> Option<Preview> {
        None
    }

    fn mouse(&self) -> Mouse {
        Mouse::Select
    }

    /// Follows the mouse over the 3D view, on every frame.
    fn pointer(&mut self, _pointer: &Pointer<'_>, _target: &Target<'_>) {}

    /// Paints over the 3D view, under the handles.
    fn paint(&self, _painter: &egui::Painter, _viewport: &Viewport) {}

    /// The point of view to change to, once.
    fn take_look(&mut self) -> Option<Look> {
        None
    }

    /// Esc: goes one step back in what is being prepared. Returns false when
    /// there is nothing to go back to.
    fn back(&mut self) -> bool {
        false
    }

    /// The drag of a handle was cancelled, or its change was refused.
    fn drag_cancelled(&mut self) {
        self.reset();
    }

    /// The change was made: what a drag has set is no longer to be undone.
    fn applied(&mut self) {}

    /// The change of `text`, the evaluated code. No edits when there is
    /// nothing to do.
    fn edit(&self, target: &Target<'_>, text: &str) -> Result<Change, String>;
}

/// The open document, as the tools need it.
pub struct View<'a> {
    pub path: &'a Path,
    /// The code the model was made from, still as it is in the editor.
    pub text: &'a str,
    pub revision: u64,
    /// Changes when the model is replaced.
    pub generation: u64,
    /// The solid, or the filled 2D drawing.
    pub model: Option<&'a Mesh>,
    pub provenance: Option<&'a Provenance>,
    pub selection: Option<&'a Selection>,
    pub second: Option<&'a Selection>,
    pub elements: Option<Picked<'a>>,
}

/// Why the code cannot be changed now.
pub enum Blocked {
    /// For a moment: the code is being evaluated.
    Busy,
    Reason(String),
}

pub type ViewResult<'a> = Result<View<'a>, Blocked>;

/// What the application must do for a tool.
#[derive(Debug, PartialEq)]
pub enum ToolEvent {
    None,
    /// Change the code, if its revision is still this one.
    Apply {
        change: Change,
        revision: u64,
    },
    /// Tell the user why nothing was done.
    Failed(String),
}

/// Identifies a selection in a render.
type SelectionKey = Option<(SourceRef, usize, u32)>;

struct Cached {
    /// Render, first and second selection the objects were made for, and
    /// revision of the selected faces or edges.
    key: (u64, SelectionKey, SelectionKey, Option<u64>),
    object: Result<Object, String>,
    second: Result<Object, String>,
}

impl Cached {
    fn target<'a>(&'a self, view: Option<&View<'a>>) -> Target<'a> {
        Target {
            object: &self.object,
            second: &self.second,
            elements: view.and_then(|v| v.elements),
            code: view.and_then(|v| {
                Some(Code {
                    path: v.path,
                    text: v.text,
                    model: v.model?,
                    provenance: v.provenance?,
                })
            }),
        }
    }
}

/// The tools and the one in use.
pub struct Tools {
    tools: Vec<Box<dyn Tool>>,
    active: Option<usize>,
    gizmo: Gizmo,
    cached: Option<Cached>,
    /// The preview that is in the viewport instead of the selection.
    shown: Option<Preview>,
    /// Boxes around the objects of the preview.
    boxes: Vec<[DVec3; 2]>,
    /// A change of several copies, with the revision of its text, waiting for
    /// the user's answer.
    asking: Option<(Change, u64)>,
    /// The object, in this revision of the text, for which the user has
    /// already agreed to change all the copies.
    confirmed: Option<(TextRange, u64)>,
}

impl Default for Tools {
    fn default() -> Self {
        Self {
            tools: all(),
            active: None,
            gizmo: Gizmo::default(),
            cached: None,
            shown: None,
            boxes: Vec::new(),
            asking: None,
            confirmed: None,
        }
    }
}

impl Tools {
    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn is_current(&self, index: usize) -> bool {
        self.active == Some(index)
    }

    /// What clicks must select for a tool.
    pub fn pick_mode(&self, index: usize) -> PickMode {
        self.tools[index].pick_mode()
    }

    /// How many faces or edges can be selected together.
    pub fn most_elements(&self) -> usize {
        self.active.map_or(2, |i| self.tools[i].most_elements())
    }

    /// Whether the tool stays in use after it was chosen.
    pub fn stays(&self, index: usize) -> bool {
        !self.tools[index].runs_at_once()
    }

    pub fn leave(&mut self) {
        self.cancel();
        self.active = None;
    }

    /// Clicks now select something else: leaves a tool that does not work with
    /// it.
    pub fn mode_changed(&mut self, mode: PickMode) {
        if self.active.is_some_and(|i| self.pick_mode(i) != mode) {
            self.leave();
        }
    }

    /// Another file was opened.
    pub fn document_changed(&mut self) {
        self.leave();
        self.cached = None;
        self.confirmed = None;
    }

    /// Whether a question is on the screen.
    pub fn is_asking(&self) -> bool {
        self.asking.is_some()
    }

    /// Whether there is something for Esc to cancel.
    pub fn can_cancel(&self) -> bool {
        self.gizmo.is_dragging()
    }

    /// Forgets the change being prepared.
    pub fn cancel(&mut self) {
        self.gizmo.cancel();
        self.asking = None;
        if let Some(index) = self.active {
            self.tools[index].reset();
        }
    }

    /// Puts a handle back where it was before it was dragged.
    pub fn cancel_drag(&mut self) {
        self.gizmo.cancel();
        self.asking = None;
        if let Some(index) = self.active {
            self.tools[index].drag_cancelled();
        }
    }

    /// Goes one step back in the tool, if it has something to go back to.
    pub fn back(&mut self) -> bool {
        self.active.is_some_and(|i| self.tools[i].back())
    }

    /// The highlight of the viewport was replaced, and with it the preview.
    pub fn highlight_replaced(&mut self) {
        self.shown = None;
        self.boxes.clear();
    }

    /// Follows the document: to be called before the other functions, when it
    /// may have changed.
    pub fn update(&mut self, view: &ViewResult<'_>) {
        let Ok(view) = view else {
            if self.gizmo.is_dragging() {
                self.cancel();
            }
            return;
        };
        let key_of = |s: Option<&Selection>| s.map(|s| (s.current().source, s.level, s.instance));
        let key = (
            view.generation,
            key_of(view.selection),
            key_of(view.second),
            view.elements.map(|e| e.revision),
        );
        if self.cached.as_ref().is_some_and(|c| c.key == key) {
            return;
        }
        let object_of = |selection: Option<&Selection>, missing: &str| {
            let (Some(model), Some(provenance)) = (view.model, view.provenance) else {
                return Err("There is no object to change.".to_owned());
            };
            let selection = selection.ok_or(missing)?;
            Object::new(view.path, view.text, model, provenance, selection)
        };
        self.cached = Some(Cached {
            key,
            object: object_of(view.selection, "Click an object in the 3D view."),
            second: object_of(view.second, "Hold Shift and click the second object."),
        });
        self.cancel();
    }

    /// How many buttons and groups [`Self::ribbon`] shows.
    pub fn ribbon_size(&self) -> (usize, usize) {
        let groups = self.tools.chunk_by(|a, b| a.group() == b.group());
        (self.tools.len(), groups.count())
    }

    /// The buttons of the tools, in groups; returns the one that was clicked.
    /// `compact` leaves out the names.
    pub fn ribbon(&self, ui: &mut egui::Ui, view: &ViewResult<'_>, compact: bool) -> Option<usize> {
        let mut clicked = None;
        let mut index = 0;
        for tools in self.tools.chunk_by(|a, b| a.group() == b.group()) {
            look::ribbon_group(ui, tools[0].group().label(), compact, |ui| {
                for tool in tools {
                    if self.ribbon_button(ui, view, index, tool.as_ref(), compact) {
                        clicked = Some(index);
                    }
                    index += 1;
                }
            });
        }
        clicked
    }

    fn ribbon_button(
        &self,
        ui: &mut egui::Ui,
        view: &ViewResult<'_>,
        index: usize,
        tool: &dyn Tool,
        compact: bool,
    ) -> bool {
        let active = self.is_current(index);
        let reason = match (view, &self.cached) {
            (Err(Blocked::Reason(reason)), _) => Some(reason.clone()),
            (_, Some(cached)) => tool.availability(&cached.target(view.as_ref().ok())).err(),
            (_, None) => None,
        };
        let title = match tool.key() {
            Some(key) => format!("{} ({})", tool.label(), key.name()),
            None => tool.label().to_owned(),
        };
        let explain = |ui: &mut egui::Ui| {
            ui.set_max_width(280.0);
            ui.strong(&title);
            ui.label(tool.hint());
            if let Some(reason) = &reason {
                ui.weak(reason);
            }
        };
        ui.add_enabled_ui(active || reason.is_none(), |ui| {
            look::ribbon_button(ui, tool.icon(), tool.label(), active, compact)
        })
        .inner
        .on_hover_ui(explain)
        .on_disabled_hover_ui(explain)
        .clicked()
    }

    /// The tool whose key was pressed. Not to be called while typing.
    pub fn take_key(&self, ctx: &egui::Context) -> Option<usize> {
        self.tools.iter().position(|tool| {
            tool.key()
                .is_some_and(|key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key)))
        })
    }

    /// Starts a tool, or runs it when it needs nothing else.
    pub fn choose(&mut self, index: usize, view: &ViewResult<'_>) -> ToolEvent {
        let view = match view {
            Ok(view) => view,
            Err(Blocked::Reason(reason)) => return ToolEvent::Failed(reason.clone()),
            Err(Blocked::Busy) => {
                return ToolEvent::Failed("The code is being evaluated: try again.".into());
            }
        };
        let Some(cached) = &self.cached else {
            return ToolEvent::None;
        };
        if let Err(reason) = self.tools[index].availability(&cached.target(Some(view))) {
            return ToolEvent::Failed(reason);
        }
        if self.tools[index].runs_at_once() {
            return self.request(index, view);
        }
        self.cancel();
        self.active = Some(index);
        self.tools[index].reset();
        ToolEvent::None
    }

    /// The settings of the tool in use.
    pub fn panel(&mut self, ui: &mut egui::Ui, view: &ViewResult<'_>) -> ToolEvent {
        let Some(index) = self.active else {
            return ToolEvent::None;
        };
        let mut close = false;
        ui.horizontal(|ui| {
            let tool = &self.tools[index];
            look::title(ui, tool.icon(), tool.label());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = look::small_icon_button(ui, Icon::Close, "Leave the tool (Esc)").clicked();
            });
        });
        ui.add_space(2.0);
        if close {
            self.leave();
            return ToolEvent::None;
        }
        let Some(cached) = &self.cached else {
            ui.weak("Evaluating…");
            return ToolEvent::None;
        };
        let target = cached.target(view.as_ref().ok());
        let tool = &mut self.tools[index];
        let reason = match view {
            Err(Blocked::Reason(reason)) => Err(reason.clone()),
            // The faces and edges of the new model are not known yet.
            Err(Blocked::Busy) if tool.pick_mode() != PickMode::Code => Err("Evaluating…".into()),
            _ => tool.availability(&target),
        };
        if let Err(reason) = reason {
            ui.weak(reason);
            return ToolEvent::None;
        }
        let idle = view.is_ok() && self.asking.is_none();
        let apply = ui.add_enabled_ui(idle, |ui| tool.panel(ui, &target)).inner;
        match view {
            Ok(view) if apply => self.request(index, view),
            _ => ToolEvent::None,
        }
    }

    /// Gives the mouse over the viewport to a tool that draws on it, to be
    /// called between showing the viewport and [`Self::handles_ui`]. What the
    /// tool takes is removed from `response`.
    pub fn draw_ui(
        &mut self,
        ui: &egui::Ui,
        viewport: &mut Viewport,
        response: &mut ViewportResponse,
        view: &ViewResult<'_>,
    ) {
        viewport.set_drawing(false);
        let usable = view.as_ref().ok().filter(|_| self.asking.is_none());
        let (Some(index), Some(view), Some(cached)) = (self.active, usable, &self.cached) else {
            return;
        };
        let target = cached.target(Some(view));
        let tool = &mut self.tools[index];
        if tool.availability(&target).is_err() {
            return;
        }
        let pointer = Pointer {
            hover: response.hover,
            click: response.click,
            fine: ui.input(|i| i.modifiers.command),
            model: view.model,
        };
        tool.pointer(&pointer, &target);
        if let Some(look) = tool.take_look() {
            viewport.look_from(look.from, look.at, look.radius);
            ui.ctx().request_repaint();
        }
        if tool.mouse() != Mouse::Select {
            response.click = None;
            response.hover = None;
        }
        viewport.set_drawing(tool.mouse() == Mouse::Draw);
        let painter = ui.painter().with_clip_rect(viewport.rect());
        tool.paint(&painter, viewport);
    }

    /// The handles over the viewport, to be called right after showing it.
    pub fn handles_ui(
        &mut self,
        ui: &egui::Ui,
        viewport: &Viewport,
        view: &ViewResult<'_>,
    ) -> ToolEvent {
        self.paint_boxes(ui, viewport);
        let usable = view.as_ref().ok().filter(|_| self.asking.is_none());
        let (Some(index), Some(view), Some(cached)) = (self.active, usable, &self.cached) else {
            // Still follows the button of a cancelled drag.
            self.gizmo.ui(ui, viewport, &[]);
            return ToolEvent::None;
        };
        let target = cached.target(Some(view));
        let tool = &mut self.tools[index];
        let handles = if tool.availability(&target).is_ok() {
            tool.handles(&target)
        } else {
            Vec::new()
        };
        match self.gizmo.ui(ui, viewport, &handles) {
            GizmoEvent::None => ToolEvent::None,
            GizmoEvent::Dragged(handle, drag) => {
                tool.drag(handle, &drag, &target);
                ToolEvent::None
            }
            GizmoEvent::Clicked(handle) => {
                let drag = Drag {
                    started: true,
                    amount: 0.0,
                    grip: 0.0,
                    moved: DVec3::ZERO,
                    fine: false,
                };
                tool.drag(handle, &drag, &target);
                self.request(index, view)
            }
            GizmoEvent::Released => self.request(index, view),
        }
    }

    fn paint_boxes(&self, ui: &egui::Ui, viewport: &Viewport) {
        let painter = ui.painter().with_clip_rect(viewport.rect());
        let stroke = Stroke::new(1.0, Color32::from_rgb(90, 160, 255));
        for [a, b] in &self.boxes {
            if let (Some(a), Some(b)) = (viewport.project(*a), viewport.project(*b)) {
                painter.line_segment([a, b], stroke);
            }
        }
    }

    /// Puts the preview of the tool in the viewport, in place of the
    /// highlight of the selection. Returns true when there is none any more
    /// and the highlight must be put back.
    pub fn show_preview(
        &mut self,
        viewport: &mut Viewport,
        device: &wgpu::Device,
        view: &ViewResult<'_>,
        ctx: &egui::Context,
    ) -> bool {
        let wanted = match (self.active, &self.cached, view) {
            (Some(index), Some(cached), Ok(view)) => {
                self.tools[index].preview(&cached.target(Some(view)))
            }
            // Stays until the new model arrives.
            (Some(_), _, Err(Blocked::Busy)) => return false,
            _ => None,
        };
        if wanted == self.shown {
            return false;
        }
        let object = self.cached.as_ref().and_then(|c| c.object.as_ref().ok());
        let restore = match (&wanted, object) {
            (Some(Preview::Object(motions)), Some(object)) => {
                viewport.set_preview(device, &object.moved(motions));
                self.boxes = object.moved_boxes(motions);
                false
            }
            (Some(Preview::Mesh(mesh)), _) => {
                viewport.set_preview(device, mesh);
                self.boxes = sharp_edges(mesh);
                false
            }
            _ => {
                self.boxes.clear();
                true
            }
        };
        self.shown = wanted;
        ctx.request_repaint();
        restore
    }

    /// Asks the tool for its change; when several copies would change, the
    /// user is asked first.
    fn request(&mut self, index: usize, view: &View<'_>) -> ToolEvent {
        let Some(cached) = &self.cached else {
            return ToolEvent::None;
        };
        let change = match self.tools[index].edit(&cached.target(Some(view)), view.text) {
            Ok(change) if change.edits.is_empty() => return ToolEvent::None,
            Ok(change) => change,
            Err(reason) => {
                self.cancel_drag();
                return ToolEvent::Failed(reason);
            }
        };
        let object = cached.object.as_ref().ok().map(|o| o.statement);
        let agreed = object.is_some_and(|o| self.confirmed == Some((o, view.revision)));
        if change.copies > 1 && !agreed {
            self.asking = Some((change, view.revision));
            return ToolEvent::None;
        }
        ToolEvent::Apply {
            change,
            revision: view.revision,
        }
    }

    /// The question about a change of several copies, if there is one.
    pub fn confirm(&mut self, ctx: &egui::Context) -> ToolEvent {
        let Some((change, _)) = &self.asking else {
            return ToolEvent::None;
        };
        let copies = change.copies;
        let mut answer = None;
        egui::Modal::new(egui::Id::unique("change_copies")).show(ctx, |ui| {
            ui.set_max_width(360.0);
            ui.heading("Several copies will change");
            ui.add_space(4.0);
            ui.label(format!(
                "This code makes {copies} copies of the object, so all of them will change. To \
                 change only one, its code must be written separately."
            ));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(format!("Change all {copies}")).clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    answer = Some(false);
                }
            });
        });
        match answer {
            None => ToolEvent::None,
            Some(false) => {
                self.cancel();
                ToolEvent::None
            }
            Some(true) => {
                let Some((change, revision)) = self.asking.take() else {
                    return ToolEvent::None;
                };
                ToolEvent::Apply { change, revision }
            }
        }
    }

    /// A change was applied, giving this revision of the text, where the
    /// object is now at `followed`.
    pub fn applied(&mut self, change: &Change, followed: Option<TextRange>, revision: u64) {
        // The user agreed, now or before, if there were several copies.
        self.confirmed = followed
            .filter(|_| change.copies > 1)
            .map(|statement| (statement, revision));
        if let Some(index) = self.active {
            self.tools[index].applied();
        }
        if self.active.is_some_and(|i| self.tools[i].ends_when_done()) {
            self.leave();
        }
    }
}

/// Lines that show the shape of a preview also where it is inside the model.
fn sharp_edges(mesh: &Mesh) -> Vec<[DVec3; 2]> {
    /// More would hide the model.
    const MOST: usize = 5000;
    let edges = mesh.feature_edges(25.0);
    if edges.len() > MOST {
        return Vec::new();
    }
    edges
        .iter()
        .map(|edge| edge.map(|v| mesh.vertices[v as usize]))
        .collect()
}

// ------------------------------------------------- shared by the tools

const AXIS_NAMES: [&str; 3] = ["X", "Y", "Z"];
const NO_PLACE: &str = "The object cannot be moved here.";
const OUT_OF_PLANE: &str =
    "A 2D drawing stays on the plane Z = 0. Extrude it to move or turn it in space.";
const STRETCHED: &str =
    "The object is inside something stretched: it can be turned only around its own axes.";

/// The change that writes a transformation around a part of the object.
fn transformed(
    object: &Object,
    frame: &Frame,
    transform: &Transform,
    text: &str,
    verb: &str,
) -> Result<Change, String> {
    if object.leaves_plane(frame, transform) {
        return Err(OUT_OF_PLANE.into());
    }
    let edits =
        transform_statement(text, frame.statement, transform).map_err(|err| err.to_string())?;
    // A call written before the statement becomes the object.
    let start = object.statement.start();
    let around = edits
        .iter()
        .any(|e| e.range.is_empty() && e.range.start() == start);
    Ok(Change {
        edits,
        follow: if around {
            Follow::Around(object.statement)
        } else {
            Follow::Statement(object.statement)
        },
        copies: object.copy_count(),
        done: format!("{verb} {}", object.summary),
    })
}

/// A number field. Returns whether Enter was pressed in it.
fn number_field(ui: &mut egui::Ui, field: DragValue<'_>) -> bool {
    let response = ui.add(field.max_decimals(6));
    response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

/// Three number fields in a row, made by `field`, with the names of the axes.
/// Returns whether Enter was pressed in one of them.
fn axis_fields(
    ui: &mut egui::Ui,
    values: &mut [f64; 3],
    field: impl Fn(DragValue<'_>) -> DragValue<'_>,
) -> bool {
    let mut entered = false;
    for ((value, name), color) in values.iter_mut().zip(AXIS_NAMES).zip(AXIS_COLORS) {
        ui.horizontal(|ui| {
            ui.colored_label(color, name);
            entered |= number_field(ui, field(DragValue::new(value)));
        });
    }
    entered
}

/// A field for millimeters.
fn millimeters(field: DragValue<'_>) -> DragValue<'_> {
    field.speed(0.1).suffix(" mm")
}

/// The choice between the axes of the world and those of the object.
fn axes_choice(ui: &mut egui::Ui, axes: &mut Axes) {
    ui.horizontal(|ui| {
        ui.label("Axes:");
        ui.selectable_value(axes, Axes::World, "World");
        ui.selectable_value(axes, Axes::Own, "Object")
            .on_hover_text("The axes of the object, turned with it");
    });
}

/// A handle for each axis.
fn axis_handles(kind: HandleKind, origin: DVec3, axes: [DVec3; 3]) -> Vec<Handle> {
    axes.into_iter()
        .zip(AXIS_COLORS)
        .map(|(axis, color)| Handle {
            kind,
            origin,
            axis,
            color,
        })
        .collect()
}
