//! The colors of the app, in the light and in the dark theme, and the few
//! widgets that several parts share.
//!
//! The look is that of RustyServices: neutral surfaces, translucent lines, a
//! quiet selection with a small accent bar. Several colors come, through it,
//! from HyperTask (see `docs/third-party.md`).

use eframe::egui::{
    self, Align2, Atom, Color32, CornerRadius, FontId, Response, RichText, Role, Sense, Stroke,
    Theme, Ui, Vec2, vec2,
};

use crate::icons::Icon;

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    /// Bars around the window.
    pub frame: Color32,
    /// Side panels and console.
    pub content: Color32,
    /// What floats above: menus, windows, cards on the 3D view.
    pub raised: Color32,
    /// Text fields.
    pub field: Color32,
    pub line: Color32,
    /// The border of buttons and boxes.
    pub edge: Color32,
    pub text: Color32,
    pub secondary_text: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    /// Over the accent.
    pub accent_text: Color32,
    /// Text and icons that stand out on the other surfaces.
    pub accent_soft: Color32,
    pub warning: Color32,
    pub danger: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    /// Behind what is selected.
    pub selection: Color32,
}

const fn gray(value: u8) -> Color32 {
    Color32::from_gray(value)
}

const LIGHT: Palette = Palette {
    frame: gray(0xF3),
    content: gray(0xFC),
    raised: gray(0xFF),
    field: gray(0xFF),
    line: gray(0xE2),
    edge: gray(0xD2),
    text: gray(0x1C),
    secondary_text: gray(0x60),
    accent: Color32::from_rgb(0x2F, 0x6F, 0xE8),
    accent_hover: Color32::from_rgb(0x2A, 0x65, 0xD6),
    accent_text: gray(0xFF),
    accent_soft: Color32::from_rgb(0x1F, 0x5A, 0xCB),
    warning: Color32::from_rgb(0x8F, 0x52, 0x00),
    danger: Color32::from_rgb(0xB3, 0x26, 0x1A),
    hover: gray(0xEB),
    pressed: gray(0xE0),
    selection: Color32::from_rgb(0xD5, 0xE3, 0xFB),
};

const DARK: Palette = Palette {
    frame: gray(0x20),
    content: gray(0x19),
    raised: gray(0x2A),
    field: gray(0x12),
    line: gray(0x31),
    edge: gray(0x42),
    text: gray(0xEE),
    secondary_text: gray(0xB0),
    accent: Color32::from_rgb(0x4F, 0x8C, 0xFF),
    accent_hover: Color32::from_rgb(0x6A, 0x9D, 0xFF),
    accent_text: gray(0x10),
    accent_soft: Color32::from_rgb(0x8A, 0xB4, 0xFF),
    warning: Color32::from_rgb(0xFF, 0xB4, 0x54),
    danger: Color32::from_rgb(0xFF, 0x99, 0xA4),
    hover: gray(0x33),
    pressed: gray(0x3D),
    selection: Color32::from_rgb(0x26, 0x39, 0x5C),
};

/// The colors of the theme in use.
pub fn palette(ui: &Ui) -> &'static Palette {
    if ui.visuals().dark_mode {
        &DARK
    } else {
        &LIGHT
    }
}

impl Palette {
    fn visuals(&self, theme: Theme) -> egui::Visuals {
        let mut v = theme.default_visuals();
        v.weak_text_color = Some(self.secondary_text);
        v.panel_fill = self.content;
        v.window_fill = self.raised;
        v.window_stroke = Stroke::new(1.0, self.edge);
        v.window_corner_radius = CornerRadius::same(8);
        v.menu_corner_radius = CornerRadius::same(8);
        v.extreme_bg_color = self.field;
        v.faint_bg_color = self.hover;
        v.hyperlink_color = self.accent_soft;
        v.warn_fg_color = self.warning;
        v.error_fg_color = self.danger;
        v.selection.bg_fill = self.selection;
        v.selection.stroke = Stroke::new(1.0, self.accent_soft);
        v.slider_trailing_fill = true;

        let widgets = &mut v.widgets;
        let looks = [
            (&mut widgets.noninteractive, self.content, self.line),
            (&mut widgets.inactive, self.hover, self.edge),
            (&mut widgets.hovered, self.pressed, self.accent),
            (&mut widgets.active, self.selection, self.accent),
            (&mut widgets.open, self.pressed, self.edge),
        ];
        for (widget, fill, edge) in looks {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = Stroke::new(1.0, edge);
            widget.fg_stroke = Stroke::new(1.0, self.text);
            widget.corner_radius = CornerRadius::same(6);
            widget.expansion = 0.0;
        }
        v
    }
}

/// Gives the app its colors, for both themes.
pub fn apply(ctx: &egui::Context) {
    for (theme, palette) in [(Theme::Light, &LIGHT), (Theme::Dark, &DARK)] {
        ctx.style_mut_of(theme, |style| {
            style.visuals = palette.visuals(theme);
            style.spacing.item_spacing = vec2(8.0, 5.0);
            style.spacing.button_padding = vec2(8.0, 4.0);
            style.spacing.interact_size.y = 22.0;
        });
    }
}

/// The frame of the bars around the window.
pub fn bar(ui: &Ui) -> egui::Frame {
    egui::Frame::NONE
        .fill(palette(ui).frame)
        .inner_margin(egui::Margin::symmetric(8, 4))
}

/// The frame of what floats on the 3D view.
pub fn card(ui: &Ui) -> egui::Frame {
    let palette = palette(ui);
    egui::Frame::NONE
        .fill(palette.raised)
        .stroke(Stroke::new(1.0, palette.edge))
        .corner_radius(8)
        .inner_margin(4)
}

/// Paints the ground of something that can be clicked.
fn ground(ui: &Ui, response: &Response, selected: bool) {
    let palette = palette(ui);
    let fill = if response.is_pointer_button_down_on() {
        palette.pressed
    } else if selected {
        palette.selection
    } else if response.hovered() {
        palette.hover
    } else {
        return;
    };
    ui.painter().rect_filled(response.rect, 6.0, fill);
}

fn describe(ui: &Ui, response: &Response, selected: bool, name: &str) {
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::selected(Role::Button, enabled, selected, name));
}

/// A button with only an icon. `name` is said by the tooltip.
pub fn icon_button(ui: &mut Ui, icon: Icon, selected: bool, name: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(28.0, 26.0), Sense::click());
    describe(ui, &response, selected, name);
    if ui.is_rect_visible(rect) {
        ground(ui, &response, selected);
        let palette = palette(ui);
        let color = if selected {
            palette.accent_soft
        } else {
            palette.text
        };
        icon.paint(ui.painter(), rect, 17.0, color, palette.accent_soft);
    }
    response.on_hover_text(name).on_disabled_hover_text(name)
}

/// A small icon button at the end of a title.
pub fn small_icon_button(ui: &mut Ui, icon: Icon, name: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
    describe(ui, &response, false, name);
    ground(ui, &response, false);
    let palette = palette(ui);
    let color = palette.secondary_text;
    icon.paint(ui.painter(), rect, 14.0, color, palette.accent_soft);
    response.on_hover_text(name).on_disabled_hover_text(name)
}

/// Sides of the buttons of the ribbon, with and without the name.
pub const RIBBON_BUTTON: Vec2 = vec2(58.0, 50.0);
pub const RIBBON_ICON: Vec2 = vec2(34.0, 32.0);

/// A large button of the ribbon: the icon with the name under it, or only the
/// icon when there is little room.
pub fn ribbon_button(
    ui: &mut Ui,
    icon: Icon,
    name: &str,
    selected: bool,
    compact: bool,
) -> Response {
    let size = if compact { RIBBON_ICON } else { RIBBON_BUTTON };
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    describe(ui, &response, selected, name);
    ground(ui, &response, selected);
    let palette = palette(ui);
    let place = if compact {
        rect
    } else {
        rect.with_max_y(rect.top() + 32.0)
    };
    icon.paint(ui.painter(), place, 24.0, palette.text, palette.accent_soft);
    if !compact {
        let color = if selected {
            palette.accent_soft
        } else {
            palette.text
        };
        ui.painter().text(
            rect.center_bottom() - vec2(0.0, 4.0),
            Align2::CENTER_BOTTOM,
            name,
            FontId::proportional(11.0),
            color,
        );
    }
    response
}

/// Buttons of the ribbon that belong together, with the name of the group under
/// them and a line after.
pub fn ribbon_group(ui: &mut Ui, name: &str, compact: bool, buttons: impl FnOnce(&mut Ui)) {
    let palette = palette(ui);
    let rect = ui
        .vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(1.0, 1.0);
            let row = ui.horizontal(buttons).response.rect;
            let (caption, _) = ui.allocate_exact_size(vec2(row.width(), 13.0), Sense::hover());
            ui.painter().text(
                caption.center(),
                Align2::CENTER_CENTER,
                name,
                FontId::proportional(if compact { 9.5 } else { 10.5 }),
                palette.secondary_text,
            );
        })
        .response
        .rect;
    let (line, _) = ui.allocate_exact_size(vec2(1.0, rect.height()), Sense::hover());
    let stroke = Stroke::new(1.0, palette.line);
    let y = line.y_range().shrink(3.0);
    ui.painter().vline(line.center().x, y, stroke);
}

/// A button with an icon before its name.
pub fn button(ui: &mut Ui, icon: Icon, name: &str, selected: bool) -> Response {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let palette = palette(ui);
    let color = if selected {
        palette.accent_soft
    } else {
        palette.text
    };
    let galley = ui
        .painter()
        .layout_no_wrap(name.to_owned(), font, Color32::PLACEHOLDER);
    let size = vec2(galley.size().x + 36.0, 26.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    describe(ui, &response, selected, name);
    ground(ui, &response, selected);
    let place = rect.with_max_x(rect.left() + 28.0);
    icon.paint(ui.painter(), place, 16.0, color, palette.accent_soft);
    let at = egui::pos2(rect.left() + 28.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, color);
    response
}

/// The button that does what a panel is for, as wide as the panel.
pub fn action(ui: &mut Ui, ready: bool, name: &str) -> Response {
    let palette = palette(ui);
    let text = RichText::new(name).color(palette.accent_text);
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        for (widget, fill) in [
            (&mut widgets.inactive, palette.accent),
            (&mut widgets.hovered, palette.accent_hover),
            (&mut widgets.active, palette.accent_hover),
        ] {
            widget.weak_bg_fill = fill;
            widget.bg_stroke = Stroke::NONE;
        }
        let size = vec2(ui.available_width(), 26.0);
        let label = (Atom::grow(), text, Atom::grow());
        ui.add_enabled(ready, egui::Button::new(label).min_size(size))
    })
    .inner
}

/// The tabs of a side panel.
pub fn tabs<T: Copy + PartialEq>(ui: &mut Ui, current: &mut T, choices: &[(T, Icon, &str)]) {
    let palette = palette(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (value, icon, name) in choices {
            let selected = *value == *current;
            let response = button(ui, *icon, name, false);
            if selected {
                let mut mark = response.rect.shrink2(vec2(8.0, 0.0));
                mark.min.y = mark.max.y - 2.5;
                ui.painter().rect_filled(mark, 1.0, palette.accent);
            }
            if response.clicked() {
                *current = *value;
            }
        }
    });
    ui.add_space(1.0);
    let line = ui.available_rect_before_wrap();
    ui.painter()
        .hline(line.x_range(), line.top(), Stroke::new(1.0, palette.line));
    ui.add_space(6.0);
}

/// The title of a part of a panel.
pub fn title(ui: &mut Ui, icon: Icon, name: &str) {
    let palette = palette(ui);
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
    icon.paint(ui.painter(), rect, 16.0, palette.text, palette.accent_soft);
    ui.strong(name);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As defined by WCAG 2: from 1 to 21. Normal text needs at least 4.5.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let luminance = |c: Color32| {
            let [r, g, b, _] = egui::Rgba::from(c).to_array();
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn every_text_can_be_read() {
        for (theme, p) in [("light", &LIGHT), ("dark", &DARK)] {
            for (ground_name, ground) in [
                ("frame", p.frame),
                ("content", p.content),
                ("raised", p.raised),
                ("field", p.field),
                ("hover", p.hover),
                ("pressed", p.pressed),
                ("selection", p.selection),
            ] {
                for (name, text) in [
                    ("text", p.text),
                    ("secondary text", p.secondary_text),
                    ("accent text", p.accent_soft),
                    ("warning", p.warning),
                    ("danger", p.danger),
                ] {
                    let contrast = contrast(text, ground);
                    assert!(
                        contrast >= 4.5,
                        "{theme}: {name} on {ground_name} is {contrast}"
                    );
                }
            }
            for accent in [p.accent, p.accent_hover] {
                assert!(contrast(p.accent_text, accent) >= 4.5, "{theme}");
            }
        }
    }
}
