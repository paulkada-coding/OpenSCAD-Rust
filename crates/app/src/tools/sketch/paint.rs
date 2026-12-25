//! The grid and the drawing, painted over the 3D view.

use eframe::egui::{Align2, Color32, FontId, Painter, Pos2, Stroke, vec2};
use geometry::glam::DVec2;
use scad_syntax::edit::format_number;
use viewer::Viewport;

use super::COLOR;
use super::shape::{Drawing, Kind, Outline};
use super::sheet::{Sheet, Snap};

/// Smallest distance between two lines of the grid, in screen points.
const FINEST: f32 = 9.0;
/// Most lines of the grid in each direction.
const MOST_LINES: f64 = 150.0;
const GRID_STEPS: [f64; 8] = [1.0, 5.0, 10.0, 50.0, 100.0, 500.0, 1000.0, 5000.0];
const GRID_COLOR: Color32 = Color32::from_rgba_premultiplied(45, 55, 70, 70);
const TEXT_COLOR: Color32 = Color32::from_rgb(20, 20, 20);
const TEXT_BACK: Color32 = Color32::from_rgba_premultiplied(225, 225, 225, 225);

pub fn paint(
    painter: &Painter,
    viewport: &Viewport,
    sheet: &Sheet,
    drawing: &Drawing,
    outline: Option<&Outline>,
) {
    let screen = |p: DVec2| sheet.on_screen(viewport, p);
    let line = |a: DVec2, b: DVec2, stroke: Stroke| {
        if let (Some(a), Some(b)) = (screen(a), screen(b)) {
            painter.line_segment([a, b], stroke);
        }
    };
    let closed = |points: &[DVec2], stroke: Stroke| {
        for (&a, &b) in points.iter().zip(points.iter().cycle().skip(1)) {
            line(a, b, stroke);
        }
    };
    let stroke = Stroke::new(2.0, COLOR);
    if let Some(outline) = outline {
        closed(&outline.points(), stroke);
        return;
    }

    paint_grid(viewport, sheet, &line);
    for &(at, on) in &sheet.snaps {
        if let Some(at) = screen(at) {
            painter.circle_filled(at, if on == Snap::Corner { 2.5 } else { 2.0 }, COLOR);
        }
    }
    let Some(cursor) = drawing.cursor else {
        return;
    };
    match drawing.pending() {
        None => {}
        Some(Outline::Polygon(_)) => {
            for ends in drawing.points.windows(2) {
                line(ends[0], ends[1], stroke);
            }
            if let (Some(&first), Some(&last)) = (drawing.points.first(), drawing.points.last()) {
                line(last, cursor.at, stroke);
                // What would close it.
                line(cursor.at, first, Stroke::new(1.0, COLOR));
                let length = format_number(round(last.distance(cursor.at)));
                label(painter, screen((last + cursor.at) / 2.0), &length);
            }
            for point in drawing.points.iter().filter_map(|p| screen(*p)) {
                painter.circle_filled(point, 3.5, COLOR);
            }
        }
        Some(shape) => {
            closed(&shape.points(), stroke);
            match shape {
                Outline::Rectangle([a, b]) => {
                    let size = (b - a).abs();
                    let middle = (a + b) / 2.0;
                    let width = format_number(round(size.x));
                    let height = format_number(round(size.y));
                    label(painter, screen(DVec2::new(middle.x, b.y)), &width);
                    label(painter, screen(DVec2::new(b.x, middle.y)), &height);
                }
                Outline::Circle { center, diameter } => {
                    let text = format!("Ø {}", format_number(round(diameter)));
                    label(painter, screen(center), &text);
                }
                Outline::Polygon(_) => {}
            }
        }
    }
    // The next point, and what it is on.
    if let Some(at) = screen(cursor.at) {
        let circle_begun = drawing.kind == Kind::Circle && !drawing.points.is_empty();
        match cursor.on {
            Snap::Grid | Snap::Typed if circle_begun => {}
            Snap::Grid | Snap::Typed => {
                painter.circle_filled(at, 3.5, COLOR);
            }
            _ => {
                painter.circle_stroke(at, 7.0, stroke);
            }
        }
    }
}

/// Lengths are shown with three decimals at most.
fn round(length: f64) -> f64 {
    (length * 1e3).round() / 1e3
}

fn label(painter: &Painter, at: Option<Pos2>, text: &str) {
    let Some(at) = at else {
        return;
    };
    let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(13.0), TEXT_COLOR);
    let place = Align2::CENTER_CENTER.anchor_size(at + vec2(0.0, -14.0), galley.size());
    painter.rect_filled(place.expand(3.0), 3.0, TEXT_BACK);
    painter.galley(place.min, galley, TEXT_COLOR);
}

fn paint_grid(viewport: &Viewport, sheet: &Sheet, line: &impl Fn(DVec2, DVec2, Stroke)) {
    let center = sheet.center();
    let on_screen = |p: DVec2| sheet.on_screen(viewport, p);
    let (Some(from), Some(right), Some(up)) = (
        on_screen(center),
        on_screen(center + DVec2::X),
        on_screen(center + DVec2::Y),
    ) else {
        return;
    };
    // The size of a millimeter.
    let unit = from.distance(right).max(from.distance(up));
    let extent = (sheet.high - sheet.low).max_element();
    let step = GRID_STEPS
        .into_iter()
        .find(|step| *step as f32 * unit >= FINEST && extent / step <= MOST_LINES);
    let Some(step) = step else {
        return;
    };
    // The whole squares around the face.
    let low = ((sheet.low - sheet.grid) / step).floor();
    let high = ((sheet.high - sheet.grid) / step).ceil();
    let point = |x: f64, y: f64| sheet.grid + DVec2::new(x, y) * step;
    let stroke = |i: f64| {
        let width = if i % 10.0 == 0.0 { 1.4 } else { 0.7 };
        Stroke::new(width, GRID_COLOR)
    };
    for i in low.x as i64..=high.x as i64 {
        let x = i as f64;
        line(point(x, low.y), point(x, high.y), stroke(x));
    }
    for i in low.y as i64..=high.y as i64 {
        let y = i as f64;
        line(point(low.x, y), point(high.x, y), stroke(y));
    }
}
