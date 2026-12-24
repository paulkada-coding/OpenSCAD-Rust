//! SVG outlines for `import()`.
//!
//! Rules observed with OpenSCAD (documented in `docs/openscad-behavior.md`):
//! - closed shapes are always filled with the even-odd rule, whatever their
//!   `fill` and `stroke`; open ones (`line`, `polyline`, open paths) become
//!   the outline of their stroke, 1 user unit wide unless given;
//! - the page is flipped so that Y points up, with its bottom at y = 0;
//! - only presentation attributes and `style` are read, not style sheets.

use std::collections::HashMap;

use geometry::csg::Segments;
use geometry::glam::{DAffine2, DMat2, DVec2};
use manifold::FillRule;
use manifold::clipper::{self, End, Join};
use roxmltree::{Document, Node, ParsingOptions};

use crate::fragments::{clamp_count, cos_degrees, fragments, sin_degrees};
use crate::planar::{self, GRID, Planar};

/// Nested elements and `<use>` references deeper than this are ignored.
const MAX_DEPTH: u32 = 200;
/// Elements visited, counting every `<use>` instance.
const MAX_ELEMENTS: u32 = 2_000_000;
/// Coordinates beyond this do not fit Clipper's integer range.
const MAX_COORDINATE: f64 = 1e9;
/// Ends of an open path closer than this (user units) close it.
const CLOSE_ENOUGH: f64 = 0.1;

pub struct SvgOptions<'a> {
    pub id: Option<&'a str>,
    pub layer: Option<&'a str>,
    pub dpi: f64,
    pub tessellation: Segments,
}

#[derive(Debug, Default)]
pub struct Svg {
    /// The union of all shapes.
    pub region: Planar,
    /// Whether an element matched the `id` / `layer` filter.
    pub matched: bool,
}

/// Reads an SVG document; `Err` when it is not well-formed XML.
pub fn read(text: &str, options: &SvgOptions) -> Result<Svg, String> {
    with_document(text.trim_start_matches('\u{feff}'), |doc| {
        let mut reader = Reader {
            options,
            defs: HashMap::new(),
            page: DAffine2::IDENTITY,
            shapes: Vec::new(),
            matched: options.id.is_none() && options.layer.is_none(),
            budget: MAX_ELEMENTS,
        };
        let root = doc.root_element();
        if root.tag_name().name() == "svg" {
            let context = Context {
                matrix: DAffine2::IDENTITY,
                in_layer: options.layer.is_none(),
                in_id: options.id.is_none(),
                hidden: false,
                depth: 0,
            };
            reader.element(root, &context);
        }
        Svg {
            region: planar::union(&reader.shapes),
            matched: reader.matched,
        }
    })
}

/// Parses the text, declaring on the fly the namespace prefixes a careless
/// program left undeclared (OpenSCAD accepts them).
fn with_document<T>(text: &str, use_it: impl FnOnce(&Document) -> T) -> Result<T, String> {
    let mut text = std::borrow::Cow::Borrowed(text);
    loop {
        let options = ParsingOptions {
            allow_dtd: true,
            ..ParsingOptions::default()
        };
        let prefix = match Document::parse_with_options(&text, options) {
            Ok(doc) => return Ok(use_it(&doc)),
            Err(roxmltree::Error::UnknownNamespace(prefix, _)) => prefix,
            Err(e) => return Err(e.to_string()),
        };
        let declaration = format!(" xmlns:{prefix}=\"urn:undeclared:{prefix}\"");
        let root = text.find("<svg").map(|at| at + "<svg".len());
        let Some(at) = root.filter(|_| !text.contains(&declaration)) else {
            return Err(format!("undeclared namespace prefix '{prefix}'"));
        };
        text.to_mut().insert_str(at, &declaration);
    }
}

#[derive(Clone)]
struct Context {
    matrix: DAffine2,
    in_layer: bool,
    in_id: bool,
    hidden: bool,
    depth: u32,
}

impl Context {
    fn selected(&self) -> bool {
        self.in_layer && self.in_id
    }
}

/// One subpath of a shape, in user units.
struct Subpath {
    points: Vec<DVec2>,
    /// Filled; otherwise drawn as a stroke.
    closed: bool,
}

struct Reader<'a, 'd> {
    options: &'a SvgOptions<'a>,
    /// Elements inside the `<defs>` read so far, by id.
    defs: HashMap<&'d str, Node<'d, 'd>>,
    /// User units of the latest `<svg>` element → millimeters, Y up.
    page: DAffine2,
    shapes: Vec<Planar>,
    matched: bool,
    budget: u32,
}

impl<'d> Reader<'_, 'd> {
    fn element(&mut self, node: Node<'d, 'd>, parent: &Context) {
        if parent.depth > MAX_DEPTH || self.budget == 0 {
            return;
        }
        self.budget -= 1;
        let mut context = parent.clone();
        context.depth += 1;
        if let Some(transform) = node.attribute("transform") {
            context.matrix *= parse_transform(transform);
        }
        // The id must be inside (or on) the layer when both are asked for.
        let was_selected = parent.selected();
        context.in_layer |= local_attribute(node, "groupmode") == Some("layer")
            && local_attribute(node, "label").is_some_and(|l| Some(l) == self.options.layer);
        context.in_id |= context.in_layer
            && node
                .attribute("id")
                .is_some_and(|id| Some(id) == self.options.id);
        if context.selected() && !was_selected {
            // Asking for a hidden element shows it.
            self.matched = true;
            context.hidden = false;
        } else {
            context.hidden |= property(node, "display") == Some("none");
        }
        let kind = node.tag_name().name();
        match kind {
            "defs" => {
                for inner in node.descendants().filter(Node::is_element) {
                    if let Some(id) = inner.attribute("id") {
                        self.defs.entry(id).or_insert(inner);
                    }
                }
                return;
            }
            "use" => {
                self.instance(node, &context);
                return;
            }
            "svg" => self.page = page_transform(node, self.options.dpi),
            _ => {}
        }
        if context.selected() && !context.hidden {
            let scale = max_scale(self.page.matrix2 * context.matrix.matrix2);
            let steps = Steps {
                tessellation: &self.options.tessellation,
                scale,
            };
            if let Some(subpaths) = shape(node, kind, &steps) {
                self.fill(node, &context.matrix, &subpaths);
                return;
            }
        }
        for child in node.children().filter(Node::is_element) {
            self.element(child, &context);
        }
    }

    /// `<use>`: only elements inside an earlier `<defs>` are found, like in
    /// OpenSCAD, and symbols are not drawn.
    fn instance(&mut self, node: Node<'d, 'd>, context: &Context) {
        let target = local_attribute(node, "href")
            .and_then(|href| href.strip_prefix('#'))
            .and_then(|id| self.defs.get(id).copied());
        let Some(target) = target else { return };
        if target.tag_name().name() == "symbol" {
            return;
        }
        let mut context = context.clone();
        let shift = DVec2::new(number(node, "x"), number(node, "y"));
        context.matrix *= DAffine2::from_translation(shift);
        self.element(target, &context);
    }

    fn fill(&mut self, node: Node, matrix: &DAffine2, subpaths: &[Subpath]) {
        let to_page = self.page * *matrix;
        let mut contours: Vec<Vec<DVec2>> = Vec::new();
        for path in subpaths {
            if !path.points.iter().all(|p| in_range(*p)) {
                continue;
            }
            if path.closed {
                contours.push(path.points.clone());
            } else {
                contours.extend(stroke(node, &path.points));
            }
        }
        for p in contours.iter_mut().flatten() {
            *p = to_page.transform_point2(*p);
        }
        contours.retain(|c| c.iter().all(|p| in_range(*p)));
        let region = Planar::from_contours(&contours, FillRule::EvenOdd);
        if !region.is_empty() {
            self.shapes.push(region);
        }
    }
}

fn in_range(p: DVec2) -> bool {
    p.abs().max_element() <= MAX_COORDINATE
}

/// Largest factor by which a matrix stretches a length.
fn max_scale(m: DMat2) -> f64 {
    let (a, b) = (m.x_axis.length_squared(), m.y_axis.length_squared());
    let c = m.x_axis.dot(m.y_axis);
    ((a + b + ((a - b).powi(2) + 4.0 * c * c).sqrt()) / 2.0).sqrt()
}

// --- attributes -----------------------------------------------------------

/// An attribute by name, in any namespace (`inkscape:label`, `xlink:href`).
fn local_attribute<'d>(node: Node<'d, 'd>, name: &str) -> Option<&'d str> {
    node.attributes()
        .find(|a| a.name() == name)
        .map(|a| a.value())
}

/// A presentation attribute, or else the same property in `style`.
fn property<'d>(node: Node<'d, '_>, name: &str) -> Option<&'d str> {
    node.attribute(name).map(str::trim).or_else(|| {
        let style = node.attribute("style")?;
        style.split(';').find_map(|item| {
            let (key, value) = item.split_once(':')?;
            (key.trim() == name).then(|| value.trim())
        })
    })
}

/// A plain number. OpenSCAD reads lengths with a unit (`10mm`) as 0 in
/// every element but `<svg>`.
fn number(node: Node, name: &str) -> f64 {
    let value = node.attribute(name).and_then(|v| v.parse::<f64>().ok());
    value.filter(|v| v.is_finite()).unwrap_or(0.0)
}

/// Splits off the number at the start of `text`.
fn split_number(text: &str) -> Option<(f64, &str)> {
    let bytes = text.as_bytes();
    let digits = |mut i: usize| {
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        i
    };
    let start = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let mut end = digits(start);
    let mut count = end - start;
    if bytes.get(end) == Some(&b'.') {
        let fraction = digits(end + 1);
        count += fraction - end - 1;
        end = fraction;
    }
    if count == 0 {
        return None;
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        let exponent = digits(end + 1 + sign);
        if exponent > end + 1 + sign {
            end = exponent;
        }
    }
    let value = text[..end].parse::<f64>().ok()?;
    Some((value, &text[end..]))
}

fn skip_separators(text: &str) -> &str {
    text.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',')
}

/// Numbers separated by spaces and commas, up to the first other text.
fn numbers(text: &str) -> Vec<f64> {
    let mut out = Vec::new();
    let mut rest = skip_separators(text);
    while let Some((value, after)) = split_number(rest) {
        out.push(value);
        rest = skip_separators(after);
    }
    out
}

fn parse_transform(text: &str) -> DAffine2 {
    let mut m = DAffine2::IDENTITY;
    for call in text.split(')') {
        let Some((name, args)) = call.split_once('(') else {
            continue;
        };
        let name = skip_separators(name).trim_end();
        let a = numbers(args);
        m *= match (name, a.as_slice()) {
            ("translate", [x]) => DAffine2::from_translation(DVec2::new(*x, 0.0)),
            ("translate", [x, y]) => DAffine2::from_translation(DVec2::new(*x, *y)),
            ("scale", [s]) => DAffine2::from_scale(DVec2::splat(*s)),
            ("scale", [x, y]) => DAffine2::from_scale(DVec2::new(*x, *y)),
            ("rotate", [angle]) => DAffine2::from_mat2(rotation(*angle)),
            ("rotate", [angle, x, y]) => {
                let center = DVec2::new(*x, *y);
                DAffine2::from_translation(center)
                    * DAffine2::from_mat2(rotation(*angle))
                    * DAffine2::from_translation(-center)
            }
            ("skewX", [angle]) => {
                let t = angle.to_radians().tan();
                DAffine2::from_mat2(DMat2::from_cols_array(&[1.0, 0.0, t, 1.0]))
            }
            ("skewY", [angle]) => {
                let t = angle.to_radians().tan();
                DAffine2::from_mat2(DMat2::from_cols_array(&[1.0, t, 0.0, 1.0]))
            }
            ("matrix", [a, b, c, d, e, f]) => DAffine2::from_cols_array(&[*a, *b, *c, *d, *e, *f]),
            _ => continue,
        };
    }
    m
}

fn rotation(degrees: f64) -> DMat2 {
    let (c, s) = (cos_degrees(degrees), sin_degrees(degrees));
    DMat2::from_cols_array(&[c, s, -s, c])
}

// --- page -----------------------------------------------------------------

/// A page dimension in millimeters. `view_box` is the matching side of the
/// viewBox, the reference of percentages (and of a missing dimension).
fn page_length(text: Option<&str>, view_box: Option<f64>, dpi: f64) -> f64 {
    let unit = 25.4 / dpi;
    let full = view_box.unwrap_or(0.0);
    let Some((value, suffix)) = text.and_then(|t| split_number(t.trim())) else {
        return full * unit;
    };
    match suffix.trim() {
        "" => value * unit,
        "px" => value * 25.4 / 96.0,
        "mm" => value,
        "cm" => value * 10.0,
        "in" => value * 25.4,
        "pt" => value * 25.4 / 72.0,
        "pc" => value * 25.4 / 6.0,
        "%" => full * unit * value / 100.0,
        // Observed: font-relative sizes leave the drawing at 1 mm per unit.
        "em" | "ex" => full,
        _ => full * unit,
    }
}

/// User units → millimeters with Y up. Without a viewBox one user unit is
/// 1 mm, whatever the size of the page.
fn page_transform(node: Node, dpi: f64) -> DAffine2 {
    let view_box = node
        .attribute("viewBox")
        .map(numbers)
        .and_then(|v| <[f64; 4]>::try_from(v).ok());
    let size = DVec2::new(
        page_length(node.attribute("width"), view_box.map(|v| v[2]), dpi),
        page_length(node.attribute("height"), view_box.map(|v| v[3]), dpi),
    );
    let (mut scale, mut offset) = (DVec2::ONE, DVec2::ZERO);
    if let Some([x, y, w, h]) = view_box {
        scale = size / DVec2::new(w, h);
        let ratio = node.attribute("preserveAspectRatio").unwrap_or("");
        let mut words = ratio.split_ascii_whitespace().filter(|w| *w != "defer");
        let align = words.next().unwrap_or("xMidYMid");
        if align != "none" {
            scale = DVec2::splat(if words.next() == Some("slice") {
                scale.max_element()
            } else {
                scale.min_element()
            });
            let part = |min: &str, max: &str| {
                if align.contains(min) {
                    0.0
                } else if align.contains(max) {
                    1.0
                } else {
                    0.5
                }
            };
            let align = DVec2::new(part("xMin", "xMax"), part("YMin", "YMax"));
            offset = (size - DVec2::new(w, h) * scale) * align;
        }
        // Observed: the viewBox's top is added instead of subtracted.
        offset += DVec2::new(-x, y) * scale;
    }
    DAffine2::from_mat2_translation(
        DMat2::from_diagonal(DVec2::new(scale.x, -scale.y)),
        DVec2::new(offset.x, size.y - offset.y),
    )
}

// --- shapes ---------------------------------------------------------------

/// How finely curves are divided.
struct Steps<'a> {
    tessellation: &'a Segments,
    /// Stretch from user units to the final size.
    scale: f64,
}

impl Steps<'_> {
    /// `$fn`, `$fa` and `$fs` untouched: OpenSCAD then uses fixed counts.
    fn default_counts(&self) -> bool {
        *self.tessellation == Segments::default()
    }

    fn full_circle(&self, r: f64) -> u32 {
        if self.default_counts() {
            40
        } else {
            fragments(r.abs() * self.scale, self.tessellation)
        }
    }

    /// An arc of `sweep` degrees.
    fn arc(&self, r: f64, sweep: f64) -> u32 {
        let sweep = sweep.abs();
        if self.default_counts() {
            // Fitted: 4 at 10°, 9 at 90°, 14 at 180°, 23 at 350°.
            return clamp_count(sweep * 10.0 / 180.0 + 4.0 + 1e-9);
        }
        self.share(r, sweep)
    }

    /// Part of the circle of radius `r` covered by `sweep` degrees.
    fn share(&self, r: f64, sweep: f64) -> u32 {
        let full = f64::from(fragments(r * self.scale, self.tessellation));
        clamp_count((full * sweep / 360.0 - 1e-9).ceil()).max(1)
    }

    /// A Bézier curve, treated as an arc that turns as much as its control
    /// polygon and is as long as the mean of the polygon and its chord.
    fn bezier(&self, control: &[DVec2]) -> u32 {
        if self.default_counts() {
            return 20;
        }
        let legs: Vec<DVec2> = control
            .array_windows::<2>()
            .map(|[a, b]| b - a)
            .filter(|leg| *leg != DVec2::ZERO)
            .collect();
        let turn: f64 = legs
            .array_windows::<2>()
            .map(|[a, b]| a.angle_to(*b).abs())
            .sum();
        if turn <= 1e-12 {
            return 1;
        }
        let chord = control[0].distance(control[control.len() - 1]);
        let length = (legs.iter().map(|l| l.length()).sum::<f64>() + chord) / 2.0;
        self.share(length / turn, turn.to_degrees())
    }
}

/// The outlines of a shape element; `None` for other elements.
fn shape(node: Node, kind: &str, steps: &Steps) -> Option<Vec<Subpath>> {
    let one = |points: Vec<DVec2>, closed: bool| Some(vec![Subpath { points, closed }]);
    let points = || -> Vec<DVec2> {
        numbers(node.attribute("points").unwrap_or(""))
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| DVec2::from_array(*p))
            .collect()
    };
    let n = |name| number(node, name);
    match kind {
        "rect" => one(rect(node, steps), true),
        "circle" => one(oval(node, n("r"), n("r"), steps), true),
        "ellipse" => one(oval(node, n("rx"), n("ry"), steps), true),
        "polygon" => one(points(), true),
        "polyline" => one(points(), false),
        "line" => {
            let ends = vec![DVec2::new(n("x1"), n("y1")), DVec2::new(n("x2"), n("y2"))];
            one(ends, false)
        }
        "path" => Some(path(node.attribute("d").unwrap_or(""), steps)),
        // Not drawn by OpenSCAD either.
        "text" => Some(Vec::new()),
        _ => None,
    }
}

fn oval(node: Node, rx: f64, ry: f64, steps: &Steps) -> Vec<DVec2> {
    let center = DVec2::new(number(node, "cx"), number(node, "cy"));
    let n = steps.full_circle(rx.abs().max(ry.abs()));
    (0..n)
        .map(|i| {
            let a = 360.0 * f64::from(i) / f64::from(n);
            center + DVec2::new(rx * sin_degrees(a), ry * cos_degrees(a))
        })
        .collect()
}

fn rect(node: Node, steps: &Steps) -> Vec<DVec2> {
    let min = DVec2::new(number(node, "x"), number(node, "y"));
    let size = DVec2::new(number(node, "width"), number(node, "height"));
    let max = min + size;
    let (mut rx, mut ry) = (number(node, "rx"), number(node, "ry"));
    if node.attribute("rx").is_none() {
        rx = ry;
    } else if node.attribute("ry").is_none() {
        ry = rx;
    }
    let r = DVec2::new(rx, ry).min(size / 2.0);
    if r.min_element() <= 0.0 {
        return vec![min, DVec2::new(max.x, min.y), max, DVec2::new(min.x, max.y)];
    }
    let n = steps.arc(r.max_element(), 90.0);
    let corners = [
        (DVec2::new(max.x - r.x, min.y + r.y), -90.0),
        (max - r, 0.0),
        (DVec2::new(min.x + r.x, max.y - r.y), 90.0),
        (min + r, 180.0),
    ];
    let mut out = Vec::with_capacity(4 * (n as usize + 1));
    for (center, start) in corners {
        out.extend((0..=n).map(|i| {
            let a = start + 90.0 * f64::from(i) / f64::from(n);
            center + r * DVec2::new(cos_degrees(a), sin_degrees(a))
        }));
    }
    out
}

/// Outline of an open path drawn with its stroke. The width does not come
/// from parent elements; an unreadable or tiny one counts as 1.
fn stroke(node: Node, points: &[DVec2]) -> Vec<Vec<DVec2>> {
    let width = property(node, "stroke-width")
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|w| (0.01..=MAX_COORDINATE).contains(w))
        .unwrap_or(1.0);
    let join = match property(node, "stroke-linejoin") {
        Some("round") => Join::Round,
        // Observed: bevels are cut like Clipper's square joins.
        Some("bevel") => Join::Square,
        _ => Join::Miter,
    };
    let end = match property(node, "stroke-linecap") {
        Some("round") => End::Round,
        Some("square") => End::Square,
        _ => End::Butt,
    };
    // `stroke-miterlimit` and `$fn` have no effect.
    let path = planar::to_path(points);
    let outline = clipper::stroke(&[path], width / 2.0 * GRID, join, end, 2.0, 0.0);
    planar::from_paths(&outline).contours
}

// --- paths ----------------------------------------------------------------

/// Reads path data. An unreadable command ends the path there.
fn path(data: &str, steps: &Steps) -> Vec<Subpath> {
    let mut b = PathBuilder::default();
    let mut rest = skip_separators(data);
    let mut command = None;
    // Control point reflected by S and T.
    let mut cubic: Option<DVec2> = None;
    let mut quadratic: Option<DVec2> = None;
    loop {
        rest = skip_separators(rest);
        let Some(first) = rest.chars().next() else {
            break;
        };
        if first.is_ascii_alphabetic() {
            command = Some(first);
            rest = &rest[1..];
            if matches!(first, 'z' | 'Z') {
                b.close();
                (cubic, quadratic, command) = (None, None, None);
                continue;
            }
        }
        let Some(c) = command else { break };
        let kind = c.to_ascii_uppercase();
        let Some(a) = arguments(kind, &mut rest) else {
            break;
        };
        let from = b.current;
        let base = if c.is_ascii_lowercase() {
            from
        } else {
            DVec2::ZERO
        };
        let p = |i: usize| base + DVec2::new(a[i], a[i + 1]);
        let (last_cubic, last_quadratic) = (cubic.take(), quadratic.take());
        match kind {
            'M' => {
                b.start(p(0));
                // More pairs after a move are lines.
                command = Some(if c == 'm' { 'l' } else { 'L' });
            }
            'L' => b.line(p(0)),
            'H' => b.line(DVec2::new(base.x + a[0], from.y)),
            'V' => b.line(DVec2::new(from.x, base.y + a[0])),
            'C' => {
                b.bezier(&[from, p(0), p(2), p(4)], steps);
                cubic = Some(p(2));
            }
            'S' => {
                let first = last_cubic.map_or(from, |c| 2.0 * from - c);
                b.bezier(&[from, first, p(0), p(2)], steps);
                cubic = Some(p(0));
            }
            'Q' => {
                b.bezier(&[from, p(0), p(2)], steps);
                quadratic = Some(p(0));
            }
            'T' => {
                let control = last_quadratic.map_or(from, |c| 2.0 * from - c);
                b.bezier(&[from, control, p(0)], steps);
                quadratic = Some(control);
            }
            'A' => b.arc(&a, p(5), steps),
            _ => break,
        }
    }
    b.finish()
}

/// The arguments of one use of a command; `None` if any is missing.
fn arguments(kind: char, rest: &mut &str) -> Option<[f64; 7]> {
    let count = match kind {
        'H' | 'V' => 1,
        'M' | 'L' | 'T' => 2,
        'S' | 'Q' => 4,
        'C' => 6,
        'A' => 7,
        _ => return None,
    };
    let mut out = [0.0; 7];
    for (i, slot) in out.iter_mut().enumerate().take(count) {
        let text = skip_separators(rest);
        // The two flags of an arc are single digits, often written without
        // separators ("0140" = 0, 1, 40).
        let flag = kind == 'A' && (i == 3 || i == 4);
        let (value, after) = match text.as_bytes().first() {
            Some(b'0') if flag => (0.0, &text[1..]),
            Some(b'1') if flag => (1.0, &text[1..]),
            _ if flag => return None,
            _ => split_number(text)?,
        };
        *slot = value;
        *rest = after;
    }
    Some(out)
}

#[derive(Default)]
struct PathBuilder {
    done: Vec<Subpath>,
    points: Vec<DVec2>,
    current: DVec2,
    start: DVec2,
    closed_one: bool,
}

impl PathBuilder {
    /// Ends the current subpath: filled if `closed` or if its ends meet.
    fn flush(&mut self, closed: bool) {
        let points = std::mem::take(&mut self.points);
        let (Some(first), Some(last)) = (points.first(), points.last()) else {
            return;
        };
        if points.len() < 2 {
            return;
        }
        let closed = closed || first.distance(*last) < CLOSE_ENOUGH;
        self.done.push(Subpath { points, closed });
    }

    fn start(&mut self, p: DVec2) {
        self.flush(false);
        self.points.push(p);
        self.current = p;
        self.start = p;
    }

    /// Observed: drawing on after a `z` without a new `M` starts from the
    /// next point, not from the current one.
    fn close(&mut self) {
        self.flush(true);
        self.closed_one = true;
        self.current = self.start;
    }

    fn line(&mut self, p: DVec2) {
        self.points.push(p);
        self.current = p;
    }

    fn bezier(&mut self, control: &[DVec2], steps: &Steps) {
        let n = steps.bezier(control);
        for i in 1..n {
            let t = f64::from(i) / f64::from(n);
            let u = 1.0 - t;
            let p = match control {
                [a, b, c] => u * u * *a + 2.0 * u * t * *b + t * t * *c,
                [a, b, c, d] => {
                    u * u * u * *a + 3.0 * u * u * t * *b + 3.0 * u * t * t * *c + t * t * t * *d
                }
                _ => return,
            };
            self.points.push(p);
        }
        self.line(control[control.len() - 1]);
    }

    /// Elliptical arc from its end points (SVG 1.1, appendix F.6.5).
    fn arc(&mut self, a: &[f64; 7], to: DVec2, steps: &Steps) {
        let from = self.current;
        if from == to {
            return;
        }
        let (mut rx, mut ry) = (a[0].abs(), a[1].abs());
        if rx == 0.0 || ry == 0.0 {
            self.line(to);
            return;
        }
        let turn = rotation(a[2]);
        let half = turn.transpose() * ((from - to) / 2.0);
        // Radii too small to reach are enlarged.
        let reach = (half / DVec2::new(rx, ry)).length();
        if reach > 1.0 {
            rx *= reach;
            ry *= reach;
        }
        let r = DVec2::new(rx, ry);
        let unit = half / r;
        let k = (1.0 / unit.length_squared() - 1.0).max(0.0).sqrt();
        let (large, positive) = (a[3] != 0.0, a[4] != 0.0);
        let k = if large == positive { -k } else { k };
        let center = k * DVec2::new(unit.y, -unit.x);
        let (u, v) = (unit - center, -unit - center);
        let start = u.y.atan2(u.x).to_degrees();
        let mut sweep = v.y.atan2(v.x).to_degrees() - start;
        if positive && sweep < 0.0 {
            sweep += 360.0;
        } else if !positive && sweep > 0.0 {
            sweep -= 360.0;
        }
        let middle = turn * (center * r) + (from + to) / 2.0;
        let n = steps.arc(rx.max(ry), sweep);
        for i in 1..n {
            let angle = start + sweep * f64::from(i) / f64::from(n);
            let p = r * DVec2::new(cos_degrees(angle), sin_degrees(angle));
            self.points.push(middle + turn * p);
        }
        self.line(to);
    }

    /// Observed: once a path has a `z`, its last subpath is filled even
    /// when it is open.
    fn finish(mut self) -> Vec<Subpath> {
        self.flush(self.closed_one);
        self.done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options<'a>(id: Option<&'a str>, layer: Option<&'a str>) -> SvgOptions<'a> {
        SvgOptions {
            id,
            layer,
            dpi: 72.0,
            tessellation: Segments::default(),
        }
    }

    /// Reads a 100 x 100 mm page with this content.
    fn page(body: &str, options: &SvgOptions) -> Svg {
        let text = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100">{body}</svg>"#
        );
        read(&text, options).unwrap()
    }

    fn area(body: &str) -> f64 {
        page(body, &options(None, None)).region.area().abs()
    }

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-3, "{a} is not {b}");
    }

    #[test]
    fn closed_shapes_are_filled_and_flipped() {
        let svg = page(
            r#"<rect x="10" y="20" width="30" height="5" fill="none"/>"#,
            &options(None, None),
        );
        let (min, max) = svg.region.bounds();
        assert!(min.distance(DVec2::new(10.0, 75.0)) < 1e-6, "{min}");
        assert!(max.distance(DVec2::new(40.0, 80.0)) < 1e-6, "{max}");
    }

    #[test]
    fn paths_and_strokes() {
        // Relative commands without separators, with a hole.
        close(
            area(r#"<path d="M10 10h20v20h-20zm5 5v10h10v-10z"/>"#),
            300.0,
        );
        close(
            area(r#"<line x1="10" y1="10" x2="30" y2="10" stroke-width="2"/>"#),
            40.0,
        );
        close(
            area(r#"<line x1="10" y1="10" x2="30" y2="10" style="stroke-width:3"/>"#),
            60.0,
        );
        close(
            area(r#"<g transform="scale(2)"><rect width="3" height="4"/></g>"#),
            48.0,
        );
        close(area(r#"<text x="10" y="10">hello</text>"#), 0.0);
        close(
            area(r#"<rect width="3" height="4" style="display:none"/>"#),
            0.0,
        );
    }

    #[test]
    fn filters_and_references() {
        let body =
            r#"<g id="a"><rect width="3" height="4"/></g><rect id="b" width="5" height="5"/>"#;
        let only = page(body, &options(Some("a"), None));
        assert!(only.matched);
        close(only.region.area().abs(), 12.0);
        assert!(!page(body, &options(Some("c"), None)).matched);
        assert!(!page(body, &options(None, Some("a"))).matched);
        close(
            area(
                r##"<defs><rect id="r" width="2" height="2"/></defs><use href="#r"/><use href="#r" x="9"/>"##,
            ),
            8.0,
        );
    }

    #[test]
    fn malformed_files_do_not_panic() {
        assert!(read("", &options(None, None)).is_err());
        assert!(read("<svg><g></svg>", &options(None, None)).is_err());
        for body in [
            r#"<path d="M"/>"#,
            r#"<path d="L5 5 z Q 1"/>"#,
            r#"<path d="M0 0 A 0 0 0 0 0 0 0 z"/>"#,
            r#"<path d="M1e300 1 L nan inf 5 5 z"/>"#,
            r#"<polygon points="1,2 3"/>"#,
            r#"<circle r="-5"/>"#,
            r#"<rect width="1e400" height="5"/>"#,
            r##"<defs><g id="x"><use href="#x"/></g></defs><use href="#x"/>"##,
            r#"<g transform="matrix(1 2 scale("><rect width="1" height="1"/></g>"#,
        ] {
            page(body, &options(None, None));
        }
    }
}
