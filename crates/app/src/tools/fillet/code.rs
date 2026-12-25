//! The OpenSCAD code of fillets and chamfers: the helper modules added to the
//! file and the calls that use them.

use geometry::glam::DVec3;
use geometry::instance::InstanceShape;
use scad_syntax::ast::StatementKind;
use scad_syntax::edit::{
    ArgumentKind, EditError, Slot, add_module, apply_edits, attach_to_statement, find_argument,
    format_number, map_range, nested_calls, wrap_children,
};
use scad_syntax::{SyntaxKind, TextRange, parse};

use super::Shape;
use super::plan::{End, MARGIN, Outline, Part, Piece, Plan, spread, turn_between};

/// `$fn` for the files that never set how round things are.
const DEFAULT_SIDES: u32 = 64;

/// A module written in the user's file.
struct Helper {
    name: &'static str,
    definition: &'static str,
}

// The shapes go 0.001 mm past the faces (`plan::MARGIN`), along the first and
// last side of the arc: no surface of theirs lies on a face of the object.
const FILLET_EDGE: Helper = Helper {
    name: "fillet_edge",
    definition: "\
// Shape to cut from the edge p1-p2 to round it (or to add, inside a corner). a, b: directions its two faces look toward, r: radius, over: extra length at the ends.
module fillet_edge(p1, p2, a, b, r, over = [0.001, 0.001]) {
    z = (p2 - p1) / norm(p2 - p1);
    x = a / norm(a);
    y = cross(z, x);
    turn = atan2(b * y, b * x);
    steps = max(1, ceil(abs(turn) / 360 * ($fn > 0 ? $fn : max(5, min(360 / $fa, 2 * PI * r / $fs)))));
    far = r * tan(turn / 2);
    reach = far + 0.001 / tan(turn / steps / 2);
    arc = [for (i = [1:1:steps - 1]) [r * cos(i * turn / steps) - r, r * sin(i * turn / steps) - far]];
    first = [0.001, -reach];
    last = 0.001 * [cos(turn), sin(turn)] + reach * [-sin(turn), cos(turn)];
    multmatrix([[x.x, y.x, z.x, p1.x], [x.y, y.y, z.y, p1.y], [x.z, y.z, z.z, p1.z], [0, 0, 0, 1]])
        translate([0, 0, -over[0]])
            linear_extrude(height = norm(p2 - p1) + over[0] + over[1])
                polygon(concat([first], arc, [last, [0.001, 0.001 * tan(turn / 2)]]));
}",
};

const CHAMFER_EDGE: Helper = Helper {
    name: "chamfer_edge",
    definition: "\
// Shape to cut from the edge p1-p2 to bevel it (or to add, inside a corner). a, b: directions its two faces look toward, size: width on each face, over: extra length at the ends.
module chamfer_edge(p1, p2, a, b, size, over = [0.001, 0.001]) {
    z = (p2 - p1) / norm(p2 - p1);
    x = a / norm(a);
    y = cross(z, x);
    turn = atan2(b * y, b * x);
    reach = sign(turn) * size + 0.001 / tan(turn / 2);
    first = [0.001, -reach];
    last = 0.001 * [cos(turn), sin(turn)] + reach * [-sin(turn), cos(turn)];
    multmatrix([[x.x, y.x, z.x, p1.x], [x.y, y.y, z.y, p1.y], [x.z, y.z, z.z, p1.z], [0, 0, 0, 1]])
        translate([0, 0, -over[0]])
            linear_extrude(height = norm(p2 - p1) + over[0] + over[1])
                polygon([first, last, [0.001, 0.001 * tan(turn / 2)]]);
}",
};

const FILLET_RIM: Helper = Helper {
    name: "fillet_rim",
    definition: "\
// Shape to cut from the round edge through p to round it (or to add, inside a corner). up: direction its flat face looks toward, r: radius, hole: its other face looks toward the center.
module fillet_rim(center, p, up, r, hole = false, angle = 360) {
    size = norm(p - center);
    x = (p - center) / size;
    z = up / norm(up);
    y = cross(z, x);
    side = hole ? -1 : 1;
    steps = max(1, ceil(($fn > 0 ? $fn : max(5, min(360 / $fa, 2 * PI * r / $fs))) / 4));
    reach = r + 0.001 / tan(45 / steps);
    arc = [for (i = [1:1:steps - 1]) [size - side * r * (1 - sin(i * 90 / steps)), -r * (1 - cos(i * 90 / steps))]];
    first = [max(0, size - side * reach), 0.001];
    last = [size + side * 0.001, -reach];
    multmatrix([[x.x, y.x, z.x, center.x], [x.y, y.y, z.y, center.y], [x.z, y.z, z.z, center.z], [0, 0, 0, 1]])
        rotate_extrude(angle = angle)
            polygon(concat([first], arc, [last, [size + side * 0.001, 0.001]]));
}",
};

const CHAMFER_RIM: Helper = Helper {
    name: "chamfer_rim",
    definition: "\
// Shape to cut from the round edge through p to bevel it (or to add, inside a corner). up: direction its flat face looks toward, width: on each face, hole: its other face looks toward the center.
module chamfer_rim(center, p, up, width, hole = false, angle = 360) {
    size = norm(p - center);
    x = (p - center) / size;
    z = up / norm(up);
    y = cross(z, x);
    side = hole ? -1 : 1;
    first = [max(0, size - side * (width + 0.001)), 0.001];
    last = [size + side * 0.001, -width - 0.001];
    multmatrix([[x.x, y.x, z.x, center.x], [x.y, y.y, z.y, center.y], [x.z, y.z, z.z, center.z], [0, 0, 0, 1]])
        rotate_extrude(angle = angle)
            polygon([first, last, [size + side * 0.001, 0.001]]);
}",
};

const FILLET_CORNER: Helper = Helper {
    name: "fillet_corner",
    definition: "\
// Shape that makes round the corner p where three fillet_edge meet. a, b, c: directions its three faces look toward, r: radius.
module fillet_corner(p, a, b, c, r) {
    x = a / norm(a);
    y = b / norm(b);
    z = c / norm(c);
    o = p - r * (x + y + z);
    steps = max(1, ceil(($fn > 0 ? $fn : max(5, min(360 / $fa, 2 * PI * r / $fs))) / 4));
    multmatrix([[x.x, y.x, z.x, o.x], [x.y, y.y, z.y, o.y], [x.z, y.z, z.z, o.z], [0, 0, 0, 1]])
        difference() {
            cube(r + 0.001);
            rotate_extrude(angle = 90, $fn = 4 * steps)
                polygon(concat([[0, 0]], [for (i = [0:1:steps]) r * [cos(i * 90 / steps), sin(i * 90 / steps)]]));
        }
}",
};

const HELPERS: [&Helper; 5] = [
    &FILLET_EDGE,
    &CHAMFER_EDGE,
    &FILLET_RIM,
    &CHAMFER_RIM,
    &FILLET_CORNER,
];

/// How many names are tried when the file has other modules with the same one.
const MOST_NAMES: u32 = 100;

impl Helper {
    fn with_name(&self, name: &str) -> String {
        self.definition.replacen(
            &format!("module {}(", self.name),
            &format!("module {name}("),
            1,
        )
    }

    /// The name of this module in the file: another one when the file has a
    /// different module with that name.
    fn name_in(&self, text: &str) -> Result<String, EditError> {
        let mut name = self.name.to_owned();
        for number in 2..MOST_NAMES {
            match add_module(text, &self.with_name(&name)) {
                Ok(_) => return Ok(name),
                Err(EditError::Refused(_)) => name = format!("{}_{number}", self.name),
                Err(err) => return Err(err),
            }
        }
        add_module(text, &self.with_name(&name)).map(|_| name)
    }
}

/// Whether a name is one [`Helper::name_in`] gives.
fn is_helper_name(name: &str) -> bool {
    HELPERS.iter().any(|helper| {
        name.strip_prefix(helper.name).is_some_and(|rest| {
            rest.is_empty()
                || rest
                    .strip_prefix('_')
                    .is_some_and(|n| n.parse::<u32>().is_ok())
        })
    })
}

/// Where the helper modules are defined in a file.
pub fn helper_ranges(text: &str) -> Vec<TextRange> {
    parse(text)
        .tree()
        .statements
        .iter()
        .filter(|s| matches!(&s.kind, StatementKind::ModuleDef(m) if is_helper_name(&m.name)))
        .map(|s| s.span)
        .collect()
}

/// Whether a statement is a call of this built-in module.
pub fn is_call(text: &str, statement: TextRange, module: &str) -> bool {
    nested_calls(text, statement)
        .is_ok_and(|calls| calls.first().and_then(|c| c.name.as_deref()) == Some(module))
}

// -------------------------------------------------------------- positions

/// A size as the code writes it, when it is not a number.
struct Size {
    text: String,
    /// It needs parentheses inside another formula.
    compound: bool,
}

impl Size {
    fn half(&self, sign: &str) -> String {
        if self.compound {
            format!("{sign}({}) / 2", self.text)
        } else {
            format!("{sign}{} / 2", self.text)
        }
    }

    /// What the code gives a parameter of a call. `None` when it is a number, or
    /// something that should not be written twice.
    fn of(text: &str, call: TextRange, slot: Slot<'_>) -> Option<Self> {
        let info = find_argument(text, call, slot).ok()?;
        let size = match info.kind {
            ArgumentKind::Literal { .. } | ArgumentKind::Missing { .. } => return None,
            ArgumentKind::Variable {
                name, definition, ..
            } => {
                // `size = [w, 20, 10]; cube(size);`
                let before = text[..usize::from(definition.start())].trim_end();
                let in_vector = before.ends_with('[') || before.ends_with(',');
                match slot.element.filter(|_| !info.shared && in_vector) {
                    Some(index) => Self {
                        text: format!("{name}[{index}]"),
                        compound: false,
                    },
                    None => Self {
                        text: name,
                        compound: false,
                    },
                }
            }
            ArgumentKind::Expression { text } => {
                if text.contains("rands") || text.contains('\n') || text.contains("/*") {
                    return None;
                }
                Self {
                    text,
                    compound: true,
                }
            }
        };
        // A radius given as a diameter.
        Some(if info.factor == 2.0 {
            Self {
                text: size.half(""),
                compound: true,
            }
        } else {
            size
        })
    }
}

/// How the code names the coordinates of a plain cube or cylinder.
#[derive(Default)]
pub struct Names {
    axes: [Vec<(f64, String)>; 3],
    /// The `$fn` in the call of the cylinder.
    sides: Option<String>,
}

impl Names {
    /// `statement`: the call that makes the shape.
    pub fn new(text: &str, statement: TextRange, shape: InstanceShape) -> Self {
        let mut names = Self::default();
        let mut name = |axis: usize, value: f64, size: Option<Size>, center: bool| {
            let Some(size) = size else {
                return;
            };
            if center {
                names.axes[axis].push((-value / 2.0, size.half("-")));
                names.axes[axis].push((value / 2.0, size.half("")));
            } else {
                names.axes[axis].push((value, size.text));
            }
        };
        match shape {
            InstanceShape::Cube { size, center } if is_call(text, statement, "cube") => {
                for axis in 0..3 {
                    let written = Size::of(text, statement, Slot::element("size", axis));
                    name(axis, size[axis], written, center);
                }
            }
            InstanceShape::Cylinder { h, r1, center, .. }
                if is_call(text, statement, "cylinder") =>
            {
                let height = Size::of(text, statement, Slot::number("h"));
                name(2, h, height, center);
                let radius = Size::of(text, statement, Slot::number("r1"));
                name(0, r1, radius, false);
                names.sides = find_argument(text, statement, Slot::number("$fn"))
                    .ok()
                    .and_then(|info| info.range)
                    .map(|range| text[range].to_owned());
            }
            _ => {}
        }
        names
    }

    /// The name of a coordinate, when it has one.
    fn find(&self, axis: usize, value: f64) -> Option<&str> {
        self.axes[axis]
            .iter()
            .find(|(named, _)| (named - value).abs() <= 1e-6 + 1e-9 * value.abs())
            .map(|(_, name)| name.as_str())
    }

    fn point(&self, p: DVec3) -> String {
        let [x, y, z] = [0, 1, 2].map(|axis| {
            self.find(axis, p[axis])
                .map_or_else(|| format_number(p[axis]), str::to_owned)
        });
        format!("[{x}, {y}, {z}]")
    }

    fn is_number(&self, p: DVec3) -> bool {
        (0..3).any(|axis| p[axis].abs() > 1e-6 && self.find(axis, p[axis]).is_none())
    }
}

/// Whether some coordinate of an edge is written as a number.
pub fn has_numbers(piece: &Piece, names: &Names) -> bool {
    match piece {
        Piece::Line { ends, .. } => ends.iter().any(|p| names.is_number(*p)),
        Piece::Rim { center, start, .. } => names.is_number(*center) || names.is_number(*start),
    }
}

/// A direction with simple numbers: its length does not matter.
fn direction(d: DVec3) -> String {
    let largest = d.abs().max_element();
    let [x, y, z] = (d / largest).to_array().map(format_number);
    format!("[{x}, {y}, {z}]")
}

// ------------------------------------------------------------------ calls

/// What the file says about how round things are.
struct Roundness {
    /// A `$fn`, `$fa` or `$fs` is set for more than one call.
    is_set: bool,
    /// The only `$fn` of the file, set at the beginning for everything.
    everywhere: Option<f64>,
}

impl Roundness {
    fn of(text: &str) -> Self {
        let special = ["$fn", "$fa", "$fs"];
        let root = parse(text).syntax();
        let is_set = root
            .descendants()
            .filter(|n| n.kind() == SyntaxKind::ASSIGNMENT)
            .any(|n| {
                n.children_with_tokens()
                    .filter_map(|e| e.into_token())
                    .find(|t| t.kind() == SyntaxKind::IDENT)
                    .is_some_and(|t| special.contains(&t.text()))
            });
        let mentions = root
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .filter(|t| t.kind() == SyntaxKind::IDENT && t.text() == "$fn")
            .count();
        let set_at_top = parse(text)
            .tree()
            .statements
            .iter()
            .find_map(|s| match &s.kind {
                StatementKind::Assignment(a) if a.name == "$fn" => match a.value.kind {
                    scad_syntax::ast::ExprKind::Number(n) => Some(n),
                    _ => None,
                },
                _ => None,
            });
        Self {
            is_set,
            everywhere: set_at_top.filter(|_| mentions == 1),
        }
    }

    /// The last argument of a fillet of straight edges.
    fn for_edges(&self) -> String {
        if self.is_set {
            String::new()
        } else {
            format!(", $fn = {DEFAULT_SIDES}")
        }
    }

    /// The last argument of the shape for a round edge, which must have the
    /// sides of the object.
    fn for_rim(&self, sides: u32, names: &Names) -> String {
        match &names.sides {
            Some(written) => format!(", $fn = {written}"),
            None if self.everywhere == Some(f64::from(sides)) => String::new(),
            None => format!(", $fn = {sides}"),
        }
    }
}

/// How the last argument of a round shape is written in this file: nothing when
/// the file already says how round things are.
pub fn sides_argument(text: &str) -> String {
    Roundness::of(text).for_edges()
}

/// The names of the modules in the file; the empty ones are not used.
struct Modules {
    edge: (&'static Helper, String),
    rim: (&'static Helper, String),
    corner: (&'static Helper, String),
}

impl Modules {
    fn find(text: &str, shape: Shape) -> Result<Self, EditError> {
        let (edge, rim) = match shape {
            Shape::Fillet => (&FILLET_EDGE, &FILLET_RIM),
            Shape::Chamfer => (&CHAMFER_EDGE, &CHAMFER_RIM),
        };
        let named = |helper: &'static Helper| Ok((helper, helper.name_in(text)?));
        Ok(Self {
            edge: named(edge)?,
            rim: named(rim)?,
            corner: named(&FILLET_CORNER)?,
        })
    }
}

/// The calls for the edges of a part; `size` is in the model.
fn calls(
    part: &Part,
    shape: Shape,
    size: f64,
    modules: &Modules,
    round: &Roundness,
) -> Vec<String> {
    let names = &part.names;
    let size = size / part.scale;
    let written = format_number(size);
    let sides = match shape {
        Shape::Fillet => round.for_edges(),
        Shape::Chamfer => String::new(),
    };
    let mut calls: Vec<String> = part
        .pieces
        .iter()
        .map(|piece| match piece {
            Piece::Line { ends, toward, over } => {
                let far = far_on_faces(shape, size, *ends, *toward);
                let over = over.map(|end: End| end.length(far));
                let over = if over == [MARGIN; 2] {
                    String::new()
                } else {
                    let [first, last] = over.map(format_number);
                    format!(", over = [{first}, {last}]")
                };
                format!(
                    "{}({}, {}, {}, {}, {written}{over}{sides});",
                    modules.edge.1,
                    names.point(ends[0]),
                    names.point(ends[1]),
                    direction(toward[0]),
                    direction(toward[1]),
                )
            }
            Piece::Rim {
                center,
                start,
                up,
                hole,
                sides,
                angle,
            } => {
                let hole = if *hole { ", hole = true" } else { "" };
                let angle = if *angle == 360.0 {
                    String::new()
                } else {
                    format!(", angle = {}", format_number(*angle))
                };
                format!(
                    "{}({}, {}, {}, {written}{hole}{angle}{});",
                    modules.rim.1,
                    names.point(*center),
                    names.point(*start),
                    direction(*up),
                    round.for_rim(*sides, names),
                )
            }
        })
        .collect();
    if shape == Shape::Fillet {
        calls.extend(part.corners.iter().map(|corner| {
            let [a, b, c] = corner.toward.map(direction);
            format!(
                "{}({}, {a}, {b}, {c}, {written}{sides});",
                modules.corner.1,
                names.point(corner.point),
            )
        }));
    }
    calls
}

/// How far the shape for a straight edge goes on its faces.
pub fn far_on_faces(shape: Shape, size: f64, ends: [DVec3; 2], toward: [DVec3; 2]) -> f64 {
    let along = (ends[1] - ends[0]).normalize_or_zero();
    size * spread(shape, turn_between(along, toward))
}

/// The text with the edges of a plan changed; `size` is in the model.
pub fn write(text: &str, plan: &Plan, shape: Shape, size: f64) -> Result<String, EditError> {
    let modules = Modules::find(text, shape)?;
    let round = Roundness::of(text);
    let mut new = text.to_owned();
    // One statement at a time: some may be inside others.
    let mut statements: Vec<TextRange> = plan.parts.iter().map(|p| p.statement).collect();
    for (index, part) in plan.parts.iter().enumerate() {
        let calls = calls(part, shape, size, &modules, &round);
        let calls: Vec<&str> = calls.iter().map(String::as_str).collect();
        let edits = attach_to_statement(&new, statements[index], part.op, &calls)?;
        new = apply_edits(&new, &edits)?;
        for statement in &mut statements[index..] {
            *statement = map_range(*statement, &edits).ok_or(EditError::OverlappingEdits)?;
        }
    }
    let is_line = |p: &Piece| matches!(p, Piece::Line { .. });
    let pieces = || plan.parts.iter().flat_map(|p| &p.pieces);
    let corners = shape == Shape::Fillet && plan.parts.iter().any(|p| !p.corners.is_empty());
    for (used, (helper, name)) in [
        (pieces().any(is_line), &modules.edge),
        (pieces().any(|p| !is_line(p)), &modules.rim),
        (corners, &modules.corner),
    ] {
        if used {
            let edits = add_module(&new, &helper.with_name(name))?;
            new = apply_edits(&new, &edits)?;
        }
    }
    Ok(new)
}

/// The text with the 2D shape of a `linear_extrude` rounded by `radius`
/// millimeters of the model.
pub fn write_offset(text: &str, outline: &Outline, radius: f64) -> Result<String, EditError> {
    let scale = outline.plan.parts.first().map_or(1.0, |p| p.scale);
    let r = format_number(radius / scale);
    let sides = Roundness::of(text).for_edges();
    let mut calls = Vec::new();
    if outline.outer {
        calls.push(format!("offset(r = {r}{sides}) offset(delta = -{r})"));
    }
    if outline.inner {
        calls.push(format!("offset(r = -{r}{sides}) offset(delta = {r})"));
    }
    let edits = wrap_children(text, outline.statement, &calls.join(" "))?;
    apply_edits(text, &edits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers_are_valid_and_found_again() {
        for helper in HELPERS {
            let edits = add_module("cube(1);\n", helper.definition).expect(helper.name);
            let text = apply_edits("cube(1);\n", &edits).expect(helper.name);
            assert_eq!(helper_ranges(&text).len(), 1);
            assert_eq!(helper.name_in(&text).as_deref(), Ok(helper.name));
            let documented = helper
                .definition
                .lines()
                .take_while(|l| l.starts_with("//"));
            assert_eq!(documented.count(), 1);
        }
    }

    #[test]
    fn modules_of_the_user_are_not_replaced() {
        let text = "module fillet_edge(a) { cube(a); }\nfillet_edge(1);\n";
        assert_eq!(FILLET_EDGE.name_in(text).as_deref(), Ok("fillet_edge_2"));
        assert!(
            FILLET_EDGE
                .with_name("fillet_edge_2")
                .contains("module fillet_edge_2(p1")
        );
        assert!(is_helper_name("fillet_edge_2"));
        assert!(!is_helper_name("fillet_edges"));
    }

    #[test]
    fn roundness_of_a_file() {
        let round = |text: &str| Roundness::of(text);
        assert_eq!(round("cube(1);").for_edges(), ", $fn = 64");
        assert_eq!(round("cylinder(r = 1, $fn = 9);").for_edges(), ", $fn = 64");
        assert_eq!(round("$fa = 5; cube(1);").for_edges(), "");
        let names = Names::default();
        let everywhere = round("$fn = 48; cylinder(r = 5);");
        assert_eq!(everywhere.for_rim(48, &names), "");
        assert_eq!(everywhere.for_rim(30, &names), ", $fn = 30");
        let mixed = round("$fn = 48; sphere(1, $fn = 9);");
        assert_eq!(mixed.for_rim(48, &names), ", $fn = 48");
    }
}
