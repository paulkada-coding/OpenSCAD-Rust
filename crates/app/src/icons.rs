//! The icons of the app: small line drawings in the color of the text, with a
//! part in the accent color. The same thing has the same icon everywhere.
//!
//! They are the SVG files of `assets/icons`, most of them from Lucide, painted
//! as lines so that they are sharp at every size and follow the theme. Only
//! what those files use is understood: `path`, `rect`, `circle` and
//! `ellipse`, with `class="accent"` for lines in the accent color and
//! `class="fill"` for convex areas lightly filled with it.

use std::sync::LazyLock;

use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, Vec2, pos2, vec2};

/// The side of the drawings.
const SIDE: f32 = 24.0;
/// Width of the lines, in units of the drawing.
const LINE: f32 = 1.6;
/// How much of the accent color is in a filled area.
const FILL: f32 = 0.28;

macro_rules! icons {
    ($($name:ident => $file:literal,)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Icon {
            $($name,)*
        }

        /// In the order of the enumeration.
        const SOURCES: &[(&str, &str)] = &[
            $(($file, include_str!(concat!("../assets/icons/", $file, ".svg"))),)*
        ];
    };
}

icons! {
    Axes => "axes",
    Box => "box",
    Check => "check",
    ChevronDown => "chevron_down",
    ChevronRight => "chevron_right",
    Circle => "circle",
    Close => "close",
    Code => "code",
    Combine => "combine",
    Condition => "condition",
    Console => "console",
    Cylinder => "cylinder",
    Difference => "difference",
    Duplicate => "duplicate",
    Edges => "edges",
    EditDrawing => "edit_drawing",
    Error => "error",
    Export3mf => "export_3mf",
    ExportStl => "export_stl",
    Extrude => "extrude",
    EyeOff => "eye_off",
    Fillet => "fillet",
    Fit => "fit",
    Grid => "grid",
    Hexagon => "hexagon",
    Hull => "hull",
    Import => "import",
    Intersection => "intersection",
    Mirror => "mirror",
    Module => "module",
    Move => "move",
    New => "new",
    Offset => "offset",
    Open => "open",
    Orthographic => "orthographic",
    PanelLeft => "panel_left",
    PanelRight => "panel_right",
    Parameters => "parameters",
    Perspective => "perspective",
    Polyhedron => "polyhedron",
    PushPull => "push_pull",
    Redo => "redo",
    Repeat => "repeat",
    Reset => "reset",
    Revolve => "revolve",
    Rotate => "rotate",
    Ruler => "ruler",
    Save => "save",
    Scale => "scale",
    SelectEdge => "select_edge",
    SelectFace => "select_face",
    SelectObject => "select_object",
    Settings => "settings",
    Sketch => "sketch",
    Sphere => "sphere",
    Square => "square",
    Text => "text",
    Transform => "transform",
    Trash => "trash",
    Tree => "tree",
    Undo => "undo",
    Union => "union",
    Warning => "warning",
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tone {
    Line,
    Accent,
    Fill,
}

#[derive(Debug, Clone, PartialEq)]
struct Part {
    points: Vec<Pos2>,
    closed: bool,
    tone: Tone,
}

static DRAWINGS: LazyLock<Vec<Vec<Part>>> = LazyLock::new(|| {
    SOURCES
        .iter()
        .map(|(name, svg)| {
            drawing(svg).unwrap_or_else(|err| {
                log::error!("icon {name}: {err}");
                Vec::new()
            })
        })
        .collect()
});

impl Icon {
    /// Paints the icon in the middle of a rectangle, as a square of this side.
    pub fn paint(self, painter: &Painter, rect: Rect, side: f32, color: Color32, accent: Color32) {
        let scale = side / SIDE;
        let corner = rect.center() - Vec2::splat(side / 2.0);
        let place = |p: &Pos2| corner + p.to_vec2() * scale;
        let width = (LINE * scale).max(1.1);
        for part in &DRAWINGS[self as usize] {
            let points: Vec<Pos2> = part.points.iter().map(place).collect();
            let color = match part.tone {
                Tone::Line => color,
                Tone::Accent => accent,
                Tone::Fill => {
                    let fill = accent.gamma_multiply(FILL);
                    painter.add(Shape::convex_polygon(points, fill, Stroke::NONE));
                    continue;
                }
            };
            if part.closed {
                painter.add(Shape::closed_line(points, Stroke::new(width, color)));
                continue;
            }
            // Round ends.
            for end in [points.first(), points.last()].into_iter().flatten() {
                painter.circle_filled(*end, width / 2.0, color);
            }
            painter.add(Shape::line(points, Stroke::new(width, color)));
        }
    }
}

fn drawing(svg: &str) -> Result<Vec<Part>, String> {
    let document = roxmltree::Document::parse(svg).map_err(|err| err.to_string())?;
    let mut parts = Vec::new();
    for node in document
        .root_element()
        .children()
        .filter(|n| n.is_element())
    {
        let tone = match node.attribute("class") {
            None => Tone::Line,
            Some("accent") => Tone::Accent,
            Some("fill") => Tone::Fill,
            Some(other) => return Err(format!("unknown class {other:?}")),
        };
        let number = |name: &str| -> Result<f32, String> {
            let value = node.attribute(name).unwrap_or("0");
            value.parse().map_err(|_| format!("{name}={value:?}"))
        };
        let mut lines = Lines::default();
        match node.tag_name().name() {
            "path" => path(node.attribute("d").unwrap_or(""), &mut lines)?,
            "rect" => {
                let min = pos2(number("x")?, number("y")?);
                let max = min + vec2(number("width")?, number("height")?);
                let r = number("rx")?;
                let around = Vec2::splat(r);
                lines.start(pos2(min.x + r, min.y));
                for (side, corner) in [
                    (pos2(max.x - r, min.y), pos2(max.x, min.y + r)),
                    (pos2(max.x, max.y - r), pos2(max.x - r, max.y)),
                    (pos2(min.x + r, max.y), pos2(min.x, max.y - r)),
                    (pos2(min.x, min.y + r), pos2(min.x + r, min.y)),
                ] {
                    lines.to(side);
                    lines.arc(around, 0.0, false, true, corner);
                }
                lines.close();
            }
            shape @ ("circle" | "ellipse") => {
                let center = pos2(number("cx")?, number("cy")?);
                let radius = if shape == "circle" {
                    Vec2::splat(number("r")?)
                } else {
                    vec2(number("rx")?, number("ry")?)
                };
                let side = vec2(radius.x, 0.0);
                lines.start(center - side);
                lines.arc(radius, 0.0, false, true, center + side);
                lines.arc(radius, 0.0, false, true, center - side);
                lines.close();
            }
            other => return Err(format!("unknown element <{other}>")),
        }
        parts.extend(lines.finished.into_iter().map(|(points, closed)| Part {
            points,
            closed,
            tone,
        }));
    }
    Ok(parts)
}

/// Lines being drawn, with the curves already divided.
#[derive(Default)]
struct Lines {
    finished: Vec<(Vec<Pos2>, bool)>,
    /// The last line can be continued.
    open: bool,
    at: Pos2,
    first: Pos2,
}

impl Lines {
    fn start(&mut self, p: Pos2) {
        (self.at, self.first) = (p, p);
        self.open = false;
    }

    fn to(&mut self, p: Pos2) {
        if !self.open {
            self.finished.push((vec![self.at], false));
            self.open = true;
        }
        if let Some((points, _)) = self.finished.last_mut()
            && points.last().is_none_or(|last| last.distance(p) > 1e-3)
        {
            points.push(p);
        }
        self.at = p;
    }

    fn close(&mut self) {
        if self.open
            && let Some((points, closed)) = self.finished.last_mut()
        {
            if points.len() > 1 && points[0].distance(points[points.len() - 1]) < 1e-2 {
                points.pop();
            }
            *closed = true;
        }
        self.at = self.first;
        self.open = false;
    }

    fn cubic(&mut self, a: Pos2, b: Pos2, end: Pos2) {
        const STEPS: usize = 10;
        let from = self.at;
        for step in 1..=STEPS {
            let t = step as f32 / STEPS as f32;
            let s = 1.0 - t;
            let p = from.to_vec2() * (s * s * s)
                + a.to_vec2() * (3.0 * s * s * t)
                + b.to_vec2() * (3.0 * s * t * t)
                + end.to_vec2() * (t * t * t);
            self.to(p.to_pos2());
        }
    }

    /// An elliptical arc, as SVG describes it.
    fn arc(&mut self, radius: Vec2, turn: f32, large: bool, sweep: bool, end: Pos2) {
        let from = self.at;
        let (mut rx, mut ry) = (radius.x.abs(), radius.y.abs());
        if rx < 1e-4 || ry < 1e-4 || from.distance(end) < 1e-4 {
            return self.to(end);
        }
        let (sin, cos) = turn.to_radians().sin_cos();
        let half = (from - end) / 2.0;
        let p = vec2(cos * half.x + sin * half.y, cos * half.y - sin * half.x);
        // Radii too small for the distance are enlarged.
        let lack = (p.x / rx).powi(2) + (p.y / ry).powi(2);
        if lack > 1.0 {
            (rx, ry) = (rx * lack.sqrt(), ry * lack.sqrt());
        }
        let around = (rx * p.y).powi(2) + (ry * p.x).powi(2);
        let mut k = (((rx * ry).powi(2) - around) / around).max(0.0).sqrt();
        if large == sweep {
            k = -k;
        }
        let c = vec2(k * rx * p.y / ry, -k * ry * p.x / rx);
        let center = from + (end - from) / 2.0 + vec2(cos * c.x - sin * c.y, sin * c.x + cos * c.y);
        let begin = ((p.y - c.y) / ry).atan2((p.x - c.x) / rx);
        let mut angle = ((-p.y - c.y) / ry).atan2((-p.x - c.x) / rx) - begin;
        if sweep && angle < 0.0 {
            angle += std::f32::consts::TAU;
        } else if !sweep && angle > 0.0 {
            angle -= std::f32::consts::TAU;
        }
        // Small arcs do not need many points.
        let steps = (angle.abs() * rx.max(ry).sqrt() * 2.0).ceil().max(2.0) as usize;
        for step in 1..steps {
            let (s, c) = (begin + angle * step as f32 / steps as f32).sin_cos();
            let (x, y) = (rx * c, ry * s);
            self.to(center + vec2(cos * x - sin * y, sin * x + cos * y));
        }
        self.to(end);
    }
}

/// Reads the numbers of a path: they can follow each other without spaces, and
/// so can the flags of an arc.
struct Reader<'a> {
    text: &'a str,
}

impl Reader<'_> {
    fn skip(&mut self) {
        self.text = self.text.trim_start_matches([' ', ',', '\n', '\r', '\t']);
    }

    fn command(&mut self) -> Option<char> {
        self.skip();
        let letter = self.text.chars().next().filter(char::is_ascii_alphabetic)?;
        self.text = &self.text[1..];
        Some(letter)
    }

    fn number(&mut self) -> Result<f32, String> {
        self.skip();
        let (mut end, mut dot) = (0, false);
        for (i, c) in self.text.char_indices() {
            match c {
                '-' | '+' if i == 0 => {}
                '.' if !dot => dot = true,
                '0'..='9' => {}
                _ => break,
            }
            end = i + 1;
        }
        let (number, rest) = self.text.split_at(end);
        self.text = rest;
        number
            .parse()
            .map_err(|_| format!("a number was expected at {rest:?}"))
    }

    fn flag(&mut self) -> Result<bool, String> {
        self.skip();
        let flag = match self.text.as_bytes().first() {
            Some(b'0') => false,
            Some(b'1') => true,
            _ => return Err(format!("a flag was expected at {:?}", self.text)),
        };
        self.text = &self.text[1..];
        Ok(flag)
    }

    fn point(&mut self, origin: Vec2) -> Result<Pos2, String> {
        Ok(pos2(self.number()?, self.number()?) + origin)
    }
}

fn path(d: &str, lines: &mut Lines) -> Result<(), String> {
    let mut reader = Reader { text: d };
    let mut command = None;
    // The second control point of the last curve, for `S`.
    let mut control = None;
    loop {
        reader.skip();
        if reader.text.is_empty() {
            return Ok(());
        }
        let written = reader.command();
        let letter = written
            .or(command)
            .ok_or_else(|| format!("a command was expected at {:?}", reader.text))?;
        let origin = if letter.is_ascii_lowercase() {
            lines.at.to_vec2()
        } else {
            Vec2::ZERO
        };
        let last_control = control.take();
        command = Some(letter);
        match letter.to_ascii_uppercase() {
            'M' => {
                lines.start(reader.point(origin)?);
                command = Some(if letter == 'm' { 'l' } else { 'L' });
            }
            'L' => lines.to(reader.point(origin)?),
            'H' => lines.to(pos2(reader.number()? + origin.x, lines.at.y)),
            'V' => lines.to(pos2(lines.at.x, reader.number()? + origin.y)),
            'C' => {
                let (a, b) = (reader.point(origin)?, reader.point(origin)?);
                lines.cubic(a, b, reader.point(origin)?);
                control = Some(b);
            }
            'S' => {
                let at = lines.at;
                let a = last_control.map_or(at, |c: Pos2| at + (at - c));
                let b = reader.point(origin)?;
                lines.cubic(a, b, reader.point(origin)?);
                control = Some(b);
            }
            'A' => {
                let radius = vec2(reader.number()?, reader.number()?);
                let turn = reader.number()?;
                let (large, sweep) = (reader.flag()?, reader.flag()?);
                lines.arc(radius, turn, large, sweep, reader.point(origin)?);
            }
            'Z' => {
                lines.close();
                command = None;
            }
            _ => return Err(format!("unknown command {letter:?}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_can_be_drawn() {
        for (name, svg) in SOURCES {
            let parts = drawing(svg).unwrap_or_else(|err| panic!("{name}: {err}"));
            assert!(!parts.is_empty(), "{name}");
            for part in &parts {
                assert!(part.points.len() > 1, "{name}: {part:?}");
                for p in &part.points {
                    let inside = Rect::from_min_max(Pos2::ZERO, pos2(SIDE, SIDE)).contains(*p);
                    assert!(inside, "{name}: {p}");
                }
            }
        }
    }

    #[test]
    fn filled_areas_are_convex() {
        for (name, svg) in SOURCES {
            for part in drawing(svg).unwrap() {
                if part.tone != Tone::Fill {
                    continue;
                }
                let n = part.points.len();
                let turns: Vec<f32> = (0..n)
                    .map(|i| {
                        let [a, b, c] = [0, 1, 2].map(|k| part.points[(i + k) % n]);
                        let (u, v) = (b - a, c - b);
                        u.x * v.y - u.y * v.x
                    })
                    .collect();
                let convex = turns.iter().all(|t| *t > -1e-2) || turns.iter().all(|t| *t < 1e-2);
                assert!(convex, "{name}");
            }
        }
    }

    #[test]
    fn arcs_go_the_right_way() {
        // Half a circle of radius 2, passing above and below.
        for (sweep, middle) in [("1", pos2(2.0, 8.0)), ("0", pos2(2.0, 12.0))] {
            let mut lines = Lines::default();
            path(&format!("M0 10a2 2 0 0{sweep}4 0"), &mut lines).unwrap();
            let (points, closed) = &lines.finished[0];
            assert!(!closed);
            assert_eq!(points.last(), Some(&pos2(4.0, 10.0)));
            let nearest = points.iter().map(|p| p.distance(middle)).reduce(f32::min);
            assert!(nearest.unwrap() < 0.4, "{sweep}: {points:?}");
        }
    }
}
