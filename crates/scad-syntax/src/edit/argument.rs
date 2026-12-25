//! Finding out what gives an argument of a call its value, and changing it.

use rowan::TextRange;

use super::text::{
    Document, byte_range, call_name, declared_name, is_bare_block, module_definition, number,
    own_tokens, scope_statements, splice, vector,
};
use super::{EditError, TextEdit, is_expr_node};
use crate::SyntaxKind::*;
use crate::lexer::lex;
use crate::{SyntaxNode, SyntaxToken, parse_number_literal};

/// The number to look for in a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot<'a> {
    /// Name of the parameter, whether the code writes it or not.
    pub name: &'a str,
    /// Which number of a vector parameter.
    pub element: Option<usize>,
}

impl<'a> Slot<'a> {
    /// A parameter that is one number: `h`, `r`, `height`.
    pub fn number(name: &'a str) -> Self {
        Self {
            name,
            element: None,
        }
    }

    /// One number of a vector: `Slot::element("size", 0)` is the X size.
    pub fn element(name: &'a str, index: usize) -> Self {
        Self {
            name,
            element: Some(index),
        }
    }
}

/// What gives an argument its value.
#[derive(Debug, Clone, PartialEq)]
pub enum ArgumentKind {
    /// A number.
    Literal { value: f64 },
    /// A variable of this file.
    Variable {
        name: String,
        /// The expression [`change_argument`] changes: the value of the
        /// assignment, or one number of it when it is a vector.
        definition: TextRange,
        /// Its value, when it is a number.
        value: Option<f64>,
        /// Places in the file that use the variable, this one included.
        uses: usize,
        /// The variable is shown by the Customizer.
        customizer: bool,
    },
    /// Anything else: a formula, a parameter of the module the call is in, a
    /// loop variable, a variable of another file.
    Expression { text: String },
    /// Not written in the call.
    Missing {
        /// The value OpenSCAD uses instead, when known.
        default: Option<f64>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArgumentInfo {
    pub kind: ArgumentKind,
    /// The parameter that gives the value in the code, which may not be the
    /// one asked for: `d` for `r`, or `r` for `r1`.
    pub written_as: String,
    /// What is written is this many times the value asked for: 2 for a radius
    /// given as a diameter.
    pub factor: f64,
    /// What is written also gives other sizes, as in `cube(10)`. Changing
    /// one of them writes them all separately: `cube([15, 10, 10])`.
    pub shared: bool,
    /// The expression in the call, when there is one.
    pub range: Option<TextRange>,
}

/// Says what gives a parameter of a call its value.
pub fn find_argument(
    source: &str,
    call: TextRange,
    slot: Slot<'_>,
) -> Result<ArgumentInfo, EditError> {
    let doc = Document::open(source)?;
    let call = doc.instantiation(call)?;
    let found = locate(&doc, &call, slot)?;
    let (kind, range, shared) = match &found.place {
        Place::Missing {
            defaults, index, ..
        } => (
            ArgumentKind::Missing {
                default: defaults.get(*index).copied(),
            },
            None,
            false,
        ),
        Place::Written {
            value,
            target,
            spread,
        } => {
            let kind = if let Some(value) = literal_number(value) {
                ArgumentKind::Literal { value }
            } else if let Some((name, binding)) = variable(value) {
                let definition = target.text_range();
                ArgumentKind::Variable {
                    definition,
                    value: literal_number(target),
                    uses: uses(&doc.root, &name, &binding),
                    customizer: is_customizer_parameter(&doc, &binding),
                    name,
                }
            } else {
                ArgumentKind::Expression {
                    text: doc.source[byte_range(value.text_range())].to_string(),
                }
            };
            (kind, Some(value.text_range()), spread.is_some())
        }
    };
    Ok(ArgumentInfo {
        kind,
        written_as: found.written_as,
        factor: found.factor,
        shared,
        range,
    })
}

/// Adds `change` to a parameter of a call, where its value comes from:
///
/// - a number is replaced;
/// - a variable has its definition changed, wherever it is used;
/// - an expression gets `+ change`, or its final `+ number` is updated;
/// - a missing argument is added.
///
/// `change` is in the unit of the parameter asked for: when the code gives a
/// diameter and `r` is asked, the diameter changes by twice as much. A change of
/// zero gives no edits.
pub fn change_argument(
    source: &str,
    call: TextRange,
    slot: Slot<'_>,
    change: f64,
) -> Result<Vec<TextEdit>, EditError> {
    let doc = Document::open(source)?;
    let call = doc.instantiation(call)?;
    let found = locate(&doc, &call, slot)?;
    let change = change * found.factor;
    if number(change)? == "0" {
        return Ok(Vec::new());
    }
    match found.place {
        Place::Written {
            target,
            spread: None,
            ..
        } => add_to(&doc, &target, change),
        Place::Written {
            value,
            spread: Some(spread),
            ..
        } => {
            // Written once for several sizes: write them one by one.
            let range = byte_range(value.text_range());
            let old = doc.source[range.clone()].to_string();
            let new = splice(doc.source, range.clone(), &add_to(&doc, &value, change)?)?;
            Ok(vec![match spread {
                Spread::Vector { count, index } => {
                    let items: Vec<&str> = (0..count)
                        .map(|i| {
                            if i == index {
                                new.as_str()
                            } else {
                                old.as_str()
                            }
                        })
                        .collect();
                    TextEdit::new(range, format!("[{}]", items.join(", ")))
                }
                Spread::Ends { argument, index } => {
                    let name = &found.written_as;
                    let (bottom, top) = if index == 0 {
                        (&new, &old)
                    } else {
                        (&old, &new)
                    };
                    TextEdit::new(
                        byte_range(argument),
                        format!("{name}1 = {bottom}, {name}2 = {top}"),
                    )
                }
            }])
        }
        Place::Missing {
            defaults,
            index,
            insertion,
        } => {
            let Some(default) = defaults.get(index) else {
                return Err(EditError::Refused(format!(
                    "'{}' is not given and its default value is not known",
                    slot.name
                )));
            };
            let new = default + change;
            let (at, new_text) = match insertion {
                Insertion::Element(at) => (at, format!(", {}", number(new)?)),
                Insertion::Argument { at, prefix, suffix } => {
                    let value = if slot.element.is_some() {
                        let mut values = defaults.clone();
                        values[index] = new;
                        vector(&values)?
                    } else {
                        number(new)?
                    };
                    (at, format!("{prefix}{value}{suffix}"))
                }
            };
            Ok(vec![TextEdit::insert(at, new_text)])
        }
    }
}

/// A list of 2D points written in the code: `points = [[0, 0], [10, 0], …]`.
#[derive(Debug, Clone, PartialEq)]
pub struct PointList {
    /// The coordinates that are numbers; `None` for formulas.
    pub points: Vec<[Option<f64>; 2]>,
    /// The variable the list is in, and the places of the file that use it.
    pub variable: Option<(String, usize)>,
}

/// Reads the points a call gives to a parameter, like `points` of `polygon()`:
/// in the call, or in the definition of a variable of the file.
pub fn find_points(source: &str, call: TextRange, name: &str) -> Result<PointList, EditError> {
    let doc = Document::open(source)?;
    let (points, variable) = point_nodes(&doc, call, name)?;
    Ok(PointList {
        points: points
            .iter()
            .map(|point| [0, 1].map(|i| literal_number(&point[i])))
            .collect(),
        variable,
    })
}

/// Gives points of a list, by their index, new coordinates. Those that are
/// `None` stay as they are; the others must be numbers in the code.
pub fn change_points(
    source: &str,
    call: TextRange,
    name: &str,
    changes: &[(usize, [Option<f64>; 2])],
) -> Result<Vec<TextEdit>, EditError> {
    let doc = Document::open(source)?;
    let (points, _) = point_nodes(&doc, call, name)?;
    let mut edits = Vec::new();
    for (index, new) in changes {
        let Some(point) = points.get(*index) else {
            return refused(format!("'{name}' has only {} points", points.len()));
        };
        for (node, new) in point.iter().zip(new) {
            let Some(new) = new else {
                continue;
            };
            let range = byte_range(node.text_range());
            if literal_number(node).is_none() {
                return refused(format!("{} is not a number", &doc.source[range]));
            }
            edits.push(TextEdit::new(range, number(*new)?));
        }
    }
    Ok(edits)
}

/// The two coordinates of each point of a list.
type PointNodes = Vec<[SyntaxNode; 2]>;

fn point_nodes(
    doc: &Document<'_>,
    call: TextRange,
    name: &str,
) -> Result<(PointNodes, Option<(String, usize)>), EditError> {
    let call = doc.instantiation(call)?;
    let module = call_name(&call).unwrap_or_default();
    if module_definition(&doc.root, &module).is_some() {
        return refused(format!("'{module}' is a module of the file"));
    }
    let Some(value) = Args::of(&call).bound(name, builtin_parameters(&module)) else {
        return refused(format!("'{name}' is not given"));
    };
    let mut list = value.clone();
    let mut found = None;
    if let Some((variable, binding)) = variable(&value) {
        found = Some((variable.clone(), uses(&doc.root, &variable, &binding)));
        list = binding.value.unwrap_or(value);
    }
    let elements = |node: &SyntaxNode| -> Option<Vec<SyntaxNode>> {
        let elements: Vec<SyntaxNode> = node.children().collect();
        let plain = elements.iter().all(|e| is_expr_node(e.kind()));
        (node.kind() == VECTOR_EXPR && plain).then_some(elements)
    };
    let points = elements(&list).and_then(|points| {
        points
            .iter()
            .map(|point| <[SyntaxNode; 2]>::try_from(elements(point)?).ok())
            .collect::<Option<PointNodes>>()
    });
    match points {
        Some(points) => Ok((points, found)),
        None => refused(format!("'{name}' is made by a formula")),
    }
}

// ---------------------------------------------------------------- arguments

pub(super) struct Argument {
    name: Option<String>,
    node: SyntaxNode,
    value: SyntaxNode,
}

/// The arguments of a call, or the variables of a `for` or `let`.
pub(super) struct Args {
    list: Option<SyntaxNode>,
    items: Vec<Argument>,
}

impl Args {
    pub fn of(call: &SyntaxNode) -> Self {
        let list = call.children().find(|n| n.kind() == ARG_LIST);
        let items = list
            .iter()
            .flat_map(SyntaxNode::children)
            .filter(|n| n.kind() == ARG)
            .filter_map(|node| {
                let named = own_tokens(&node).any(|t| t.kind() == EQ);
                Some(Argument {
                    name: if named { declared_name(&node) } else { None },
                    value: node.children().find(|n| is_expr_node(n.kind()))?,
                    node,
                })
            })
            .collect();
        Self { list, items }
    }

    /// The argument that gives `name` its value, with the parameters in the
    /// given order: named ones first, then the positional ones fill the
    /// remaining parameters.
    fn find(&self, name: &str, order: &[&str]) -> Option<&Argument> {
        let named = |n: &str| self.items.iter().rfind(|a| a.name.as_deref() == Some(n));
        if let Some(argument) = named(name) {
            return Some(argument);
        }
        let position = order
            .iter()
            .filter(|p| named(p).is_none())
            .position(|p| *p == name)?;
        self.items.iter().filter(|a| a.name.is_none()).nth(position)
    }

    /// The value of a parameter, see [`Args::find`].
    pub fn bound(&self, name: &str, order: &[&str]) -> Option<SyntaxNode> {
        self.find(name, order).map(|a| a.value.clone())
    }
}

/// Parameters of the builtin modules that positional arguments fill.
fn builtin_parameters(name: &str) -> &'static [&'static str] {
    match name {
        "cube" | "square" => &["size", "center"],
        "sphere" | "circle" => &["r"],
        "cylinder" => &["h", "r1", "r2", "center"],
        "polygon" => &["points", "paths", "convexity"],
        "polyhedron" => &["points", "faces", "convexity"],
        "translate" | "scale" | "mirror" => &["v"],
        "rotate" => &["a", "v"],
        "color" => &["c", "alpha"],
        "resize" => &["newsize", "auto", "convexity"],
        "offset" => &["r", "delta", "chamfer"],
        "linear_extrude" => &["height", "center", "convexity", "twist", "slices", "scale"],
        "rotate_extrude" => &["angle", "convexity"],
        _ => &[],
    }
}

/// Values the builtin modules use for what is not written.
fn builtin_defaults(module: &str, slot: Slot<'_>) -> Vec<f64> {
    match (module, slot.name, slot.element) {
        ("cube", "size", Some(_)) => vec![1.0; 3],
        ("square", "size", Some(_)) => vec![1.0; 2],
        ("cube" | "square", "size", None) => vec![1.0],
        ("sphere" | "circle", "r", None) | ("cylinder", "h" | "r" | "r1" | "r2", None) => {
            vec![1.0]
        }
        ("sphere" | "circle", "d", None) | ("cylinder", "d" | "d1" | "d2", None) => vec![2.0],
        ("offset", "r", None) => vec![1.0],
        ("linear_extrude", "height", None) => vec![100.0],
        ("linear_extrude", "twist", None) => vec![0.0],
        ("rotate_extrude", "angle", None) => vec![360.0],
        _ => Vec::new(),
    }
}

/// A parameter that can give the value of the one asked for.
struct Candidate {
    name: &'static str,
    factor: f64,
    /// It gives the size of both ends of a cylinder.
    both_ends: bool,
}

/// Radius and diameter can stand for each other; a diameter wins, like in
/// OpenSCAD. Empty when only the parameter itself counts.
fn round_candidates(module: &str, name: &str) -> Vec<Candidate> {
    let candidate = |name, factor, both_ends| Candidate {
        name,
        factor,
        both_ends,
    };
    // Per unit of what is asked: a diameter is written as is, or as half
    // a radius.
    let (diameter, radius) = if name.starts_with('d') {
        (1.0, 0.5)
    } else {
        (2.0, 1.0)
    };
    match (module, name) {
        ("sphere" | "circle" | "cylinder", "r" | "d") => vec![
            candidate("d", diameter, false),
            candidate("r", radius, false),
        ],
        ("cylinder", "r1" | "d1") => vec![
            candidate("d1", diameter, false),
            candidate("r1", radius, false),
            candidate("d", diameter, true),
            candidate("r", radius, true),
        ],
        ("cylinder", "r2" | "d2") => vec![
            candidate("d2", diameter, false),
            candidate("r2", radius, false),
            candidate("d", diameter, true),
            candidate("r", radius, true),
        ],
        _ => Vec::new(),
    }
}

// ----------------------------------------------------------------- location

struct Found {
    place: Place,
    written_as: String,
    factor: f64,
}

enum Place {
    Written {
        /// The expression in the call.
        value: SyntaxNode,
        /// The expression to change: `value` or the definition of the
        /// variable it is.
        target: SyntaxNode,
        spread: Option<Spread>,
    },
    Missing {
        /// The values used instead: one, or all those of a vector. Empty when
        /// not known.
        defaults: Vec<f64>,
        index: usize,
        insertion: Insertion,
    },
}

/// One expression for several sizes.
enum Spread {
    /// `cube(10)`.
    Vector { count: usize, index: usize },
    /// `cylinder(r = 5)`, whose ends are `r1` and `r2`.
    Ends { argument: TextRange, index: usize },
}

enum Insertion {
    /// `, value` after the last number of a vector.
    Element(usize),
    /// A whole argument.
    Argument {
        at: usize,
        prefix: String,
        suffix: &'static str,
    },
}

fn refused<T>(reason: impl Into<String>) -> Result<T, EditError> {
    Err(EditError::Refused(reason.into()))
}

fn locate(doc: &Document<'_>, call: &SyntaxNode, slot: Slot<'_>) -> Result<Found, EditError> {
    let Some(module) = call_name(call) else {
        return refused("an 'if' has no arguments");
    };
    let args = Args::of(call);
    let definition = module_definition(&doc.root, &module);
    let own_parameters: Vec<(String, Option<SyntaxNode>)> =
        definition.iter().flat_map(parameters).collect();
    let order: Vec<&str> = if definition.is_some() {
        own_parameters
            .iter()
            .map(|(name, _)| name.as_str())
            .collect()
    } else {
        builtin_parameters(&module).to_vec()
    };
    let builtin = definition.is_none();
    let given = |name: &str| args.find(name, &order).is_some();

    if builtin {
        if module == "cylinder"
            && matches!(slot.name, "r" | "d")
            && ["r1", "r2", "d1", "d2"].iter().any(|n| given(n))
        {
            return refused("the two ends of the cylinder have their own sizes");
        }
        if module == "linear_extrude" && slot.name == "height" && !given("height") && given("v") {
            return refused("the height is given by the vector 'v'");
        }
        if module == "offset" && slot.name == "r" && !given("r") && given("delta") {
            return refused("the offset is given by 'delta'");
        }
    }

    let candidates = if builtin {
        round_candidates(&module, slot.name)
    } else {
        Vec::new()
    };
    if candidates.is_empty() {
        if let Some(argument) = args.find(slot.name, &order) {
            let place = match slot.element {
                None => written(argument.value.clone()),
                Some(index) => element(&module, builtin, &args, argument, slot.name, index)?,
            };
            return Ok(Found {
                place,
                written_as: slot.name.to_string(),
                factor: 1.0,
            });
        }
    } else if slot.element.is_some() {
        return refused(format!("'{}' is a single number", slot.name));
    }
    for candidate in candidates {
        let Some(argument) = args.find(candidate.name, &order) else {
            continue;
        };
        let mut place = written(argument.value.clone());
        // With the other end given on its own, `r` is only about this one.
        let (index, other) = if slot.name.ends_with('1') {
            (0, ["r2", "d2"])
        } else {
            (1, ["r1", "d1"])
        };
        if candidate.both_ends
            && !other.iter().any(|n| given(n))
            && let Place::Written {
                spread,
                target,
                value,
            } = &mut place
        {
            *target = value.clone();
            *spread = Some(Spread::Ends {
                argument: argument.node.text_range(),
                index,
            });
        }
        return Ok(Found {
            place,
            written_as: candidate.name.to_string(),
            factor: candidate.factor,
        });
    }

    let defaults = if builtin {
        builtin_defaults(&module, slot)
    } else {
        own_parameters
            .iter()
            .find(|(name, _)| name == slot.name)
            .and_then(|(_, default)| default.as_ref())
            .map(|default| literal_defaults(default, slot.element.is_some()))
            .unwrap_or_default()
    };
    Ok(Found {
        place: Place::Missing {
            defaults,
            index: slot.element.unwrap_or(0),
            insertion: new_argument(call, &args, slot, &order)?,
        },
        written_as: slot.name.to_string(),
        factor: 1.0,
    })
}

/// A value that is one expression, for one size.
fn written(value: SyntaxNode) -> Place {
    let target = variable(&value)
        .and_then(|(_, binding)| binding.value)
        .unwrap_or_else(|| value.clone());
    Place::Written {
        value,
        target,
        spread: None,
    }
}

/// One number of a vector argument.
fn element(
    module: &str,
    builtin: bool,
    args: &Args,
    argument: &Argument,
    name: &str,
    index: usize,
) -> Result<Place, EditError> {
    let value = &argument.value;
    // `size = [10, 20, 30]; cube(size);`: the number is in the definition.
    let definition = variable(value)
        .and_then(|(_, binding)| binding.value)
        .filter(|v| v.kind() == VECTOR_EXPR);
    let list = definition.as_ref().unwrap_or(value);
    if list.kind() == VECTOR_EXPR {
        let elements: Vec<SyntaxNode> = list.children().collect();
        if !elements.iter().all(|e| is_expr_node(e.kind())) {
            return refused(format!("'{name}' is made by a list comprehension"));
        }
        if let Some(item) = elements.get(index) {
            return Ok(if definition.is_some() {
                Place::Written {
                    value: value.clone(),
                    target: item.clone(),
                    spread: None,
                }
            } else {
                written(item.clone())
            });
        }
        // `translate([x, y])` leaves out Z.
        if builtin
            && elements.len() == 2
            && index == 2
            && matches!(module, "translate" | "rotate" | "scale")
        {
            let neutral = if module == "scale" { 1.0 } else { 0.0 };
            return Ok(Place::Missing {
                defaults: vec![neutral; 3],
                index,
                insertion: Insertion::Element(elements[1].text_range().end().into()),
            });
        }
        return refused(format!("'{name}' has only {} numbers", elements.len()));
    }
    if !is_number(value, 0) {
        return refused(format!(
            "it is not clear from the code if '{name}' is a number or a list"
        ));
    }
    let count = match (builtin, module, name) {
        (true, "cube", "size") | (true, "scale", "v") => 3,
        (true, "square", "size") => 2,
        // One angle is a rotation around Z.
        (true, "rotate", "a") if index == 2 && args.find("v", &["a", "v"]).is_none() => {
            return Ok(written(value.clone()));
        }
        _ => return refused(format!("'{name}' is a single number")),
    };
    if index >= count {
        return refused(format!("'{name}' has only {count} numbers"));
    }
    Ok(Place::Written {
        value: value.clone(),
        target: value.clone(),
        spread: Some(Spread::Vector { count, index }),
    })
}

/// Where and how to write an argument the call does not have.
fn new_argument(
    call: &SyntaxNode,
    args: &Args,
    slot: Slot<'_>,
    order: &[&str],
) -> Result<Insertion, EditError> {
    let Some(open) = args
        .list
        .as_ref()
        .and_then(|list| own_tokens(list).find(|t| t.kind() == L_PAREN))
    else {
        return refused(format!(
            "'{}' has no argument list",
            call_name(call).unwrap_or_default()
        ));
    };
    let start = open.text_range().end().into();
    // `cube([1, 2, 3])` is how everybody writes it; other values are clearer
    // with their name.
    let unnamed = slot.element.is_some()
        && order.first() == Some(&slot.name)
        && args.items.iter().all(|a| a.name.is_some());
    Ok(match args.items.last() {
        _ if unnamed => Insertion::Argument {
            at: start,
            prefix: String::new(),
            suffix: if args.items.is_empty() { "" } else { ", " },
        },
        Some(last) => Insertion::Argument {
            at: last.node.text_range().end().into(),
            prefix: format!(", {} = ", slot.name),
            suffix: "",
        },
        None => Insertion::Argument {
            at: start,
            prefix: format!("{} = ", slot.name),
            suffix: "",
        },
    })
}

/// Names and default values of the parameters of a module.
fn parameters(definition: &SyntaxNode) -> Vec<(String, Option<SyntaxNode>)> {
    definition
        .children()
        .filter(|n| n.kind() == PARAM_LIST)
        .flat_map(|list| list.children())
        .filter(|n| n.kind() == PARAM)
        .filter_map(|param| {
            let default = param.children().find(|n| is_expr_node(n.kind()));
            Some((declared_name(&param)?, default))
        })
        .collect()
}

/// The numbers of a default value; empty when they are not all literals.
fn literal_defaults(default: &SyntaxNode, is_vector: bool) -> Vec<f64> {
    if is_vector {
        if default.kind() != VECTOR_EXPR {
            return Vec::new();
        }
        default
            .children()
            .map(|n| literal_number(&n))
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default()
    } else {
        literal_number(default).into_iter().collect()
    }
}

// -------------------------------------------------------------- expressions

/// The value of `12`, `-3.5` or `+1`.
pub(super) fn literal_number(expr: &SyntaxNode) -> Option<f64> {
    let first = own_tokens(expr).next();
    match expr.kind() {
        LITERAL => first
            .filter(|t| t.kind() == NUMBER)
            .map(|t| parse_number_literal(t.text()))
            .filter(|n| n.is_finite()),
        UNARY_EXPR => {
            let sign = match first?.kind() {
                MINUS => -1.0,
                PLUS => 1.0,
                _ => return None,
            };
            let operand = expr.children().next()?;
            literal_number(&operand).map(|n| sign * n)
        }
        _ => None,
    }
}

/// Functions that always give a number.
const NUMERIC_FUNCTIONS: &[&str] = &[
    "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "sqrt", "pow", "exp", "ln", "log",
    "floor", "ceil", "round", "min", "max", "len", "norm", "sign",
];

/// Whether an expression is certainly one number, not a list.
fn is_number(expr: &SyntaxNode, depth: usize) -> bool {
    // Variables defined through each other.
    if depth > 32 {
        return false;
    }
    let all_numbers = || expr.children().all(|n| is_number(&n, depth + 1));
    let operator = own_tokens(expr).next().map(|t| t.kind());
    match expr.kind() {
        LITERAL => operator == Some(NUMBER),
        PAREN_EXPR => all_numbers(),
        UNARY_EXPR => matches!(operator, Some(PLUS | MINUS)) && all_numbers(),
        BINARY_EXPR => {
            matches!(
                operator,
                Some(PLUS | MINUS | STAR | SLASH | PERCENT | CARET)
            ) && all_numbers()
        }
        NAME_REF => variable(expr)
            .and_then(|(_, binding)| binding.value)
            .is_some_and(|value| is_number(&value, depth + 1)),
        CALL_EXPR => expr.children().next().is_some_and(|callee| {
            callee.kind() == NAME_REF
                && NUMERIC_FUNCTIONS.contains(&callee.text().to_string().as_str())
        }),
        _ => false,
    }
}

/// `+` and `-` would take only a part of these expressions.
fn needs_parentheses(expr: &SyntaxNode) -> bool {
    match expr.kind() {
        TERNARY_EXPR | LET_EXPR | ASSERT_EXPR | ECHO_EXPR | FUNCTION_LIT => true,
        BINARY_EXPR => own_tokens(expr)
            .next()
            .is_some_and(|t| !matches!(t.kind(), PLUS | MINUS | STAR | SLASH | PERCENT | CARET)),
        _ => false,
    }
}

/// Adds a number to an expression that stands on its own (an argument, a list
/// element, the value of an assignment).
fn add_to(doc: &Document<'_>, expr: &SyntaxNode, change: f64) -> Result<Vec<TextEdit>, EditError> {
    let range = byte_range(expr.text_range());
    if let Some(old) = literal_number(expr) {
        return Ok(vec![TextEdit::new(range, number(old + change)?)]);
    }
    if matches!(
        expr.kind(),
        LITERAL | VECTOR_EXPR | RANGE_EXPR | FUNCTION_LIT
    ) {
        return refused(format!("{} is not a number", &doc.source[range]));
    }
    if let Some((left, operator, right, old)) = trailing_number(expr) {
        let new = number(old + change)?;
        let added = usize::from(left.text_range().end())..range.end;
        if new == "0" && !doc.has_comment(added.clone()) {
            return Ok(vec![TextEdit::delete(added)]);
        }
        let (sign, amount) = match new.strip_prefix('-') {
            Some(amount) => ("-", amount),
            None => ("+", new.as_str()),
        };
        let mut edits = Vec::new();
        if operator.text() != sign {
            edits.push(TextEdit::new(byte_range(operator.text_range()), sign));
        }
        edits.push(TextEdit::new(byte_range(right.text_range()), amount));
        return Ok(edits);
    }
    let new = number(change)?;
    let added = match new.strip_prefix('-') {
        Some(amount) => format!(" - {amount}"),
        None => format!(" + {new}"),
    };
    Ok(if needs_parentheses(expr) {
        vec![
            TextEdit::insert(range.start, "("),
            TextEdit::insert(range.end, format!("){added}")),
        ]
    } else {
        vec![TextEdit::insert(range.end, added)]
    })
}

/// Splits `anything + 5` in its two sides, the operator and the signed number.
fn trailing_number(expr: &SyntaxNode) -> Option<(SyntaxNode, SyntaxToken, SyntaxNode, f64)> {
    if expr.kind() != BINARY_EXPR {
        return None;
    }
    let operator = own_tokens(expr).next()?;
    let sign = match operator.kind() {
        PLUS => 1.0,
        MINUS => -1.0,
        _ => return None,
    };
    let mut sides = expr.children();
    let left = sides.next()?;
    let right = sides.next()?;
    let value = literal_number(&right).filter(|_| right.kind() == LITERAL)?;
    Some((left, operator, right, sign * value))
}

// ---------------------------------------------------------------- variables

/// Where a variable gets its value.
struct Binding {
    /// Identifies the binding: an assignment, an argument or a parameter.
    at: TextRange,
    /// Its value, unless it changes from one use to another (loop variables,
    /// parameters).
    value: Option<SyntaxNode>,
    /// An assignment of the file itself, outside of any module or block.
    top_level: bool,
}

/// The variable an expression consists of, if its value is written in this
/// file.
fn variable(expr: &SyntaxNode) -> Option<(String, Binding)> {
    if expr.kind() != NAME_REF {
        return None;
    }
    let name = declared_name(expr)?;
    let binding = resolve(expr, &name).filter(|b| b.value.is_some())?;
    Some((name, binding))
}

/// Finds what `name` means at the position of `from`. `None` for variables
/// that come from another file, and for `$` ones, which depend on the caller.
fn resolve(from: &SyntaxNode, name: &str) -> Option<Binding> {
    if name.starts_with('$') {
        return None;
    }
    let at = from.text_range();
    let has_name = |n: &SyntaxNode| declared_name(n).as_deref() == Some(name);
    for scope in from.ancestors().skip(1) {
        let found = match scope.kind() {
            // Bare blocks belong to the scope around them. The last
            // assignment of a scope counts, wherever it is.
            SOURCE_FILE | BLOCK if !is_bare_block(&scope) => scope_statements(&scope)
                .into_iter()
                .rfind(|s| {
                    s.kind() == ASSIGNMENT && has_name(s) && !s.text_range().contains_range(at)
                })
                .map(|s| Binding {
                    at: s.text_range(),
                    value: s.children().find(|n| is_expr_node(n.kind())),
                    top_level: scope.kind() == SOURCE_FILE,
                }),
            LET_EXPR | LC_LET => bound_by(&scope, name, at, true),
            LC_FOR | LC_FOR_C => bound_by(&scope, name, at, false),
            MODULE_CALL => match call_name(&scope).as_deref() {
                Some("let") => bound_by(&scope, name, at, true),
                Some("for" | "intersection_for") => bound_by(&scope, name, at, false),
                _ => None,
            },
            MODULE_DEF | FUNCTION_DEF | FUNCTION_LIT => scope
                .children()
                .find(|n| n.kind() == PARAM_LIST)
                // Default values do not see the other parameters.
                .filter(|list| !list.text_range().contains_range(at))
                .and_then(|list| list.children().find(|p| p.kind() == PARAM && has_name(p)))
                .map(|p| Binding {
                    at: p.text_range(),
                    value: None,
                    top_level: false,
                }),
            _ => None,
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

/// A variable of a `let` or `for`. Each one sees only those before it.
fn bound_by(scope: &SyntaxNode, name: &str, at: TextRange, constant: bool) -> Option<Binding> {
    let args = Args::of(scope);
    let inside = args
        .list
        .as_ref()
        .is_some_and(|list| list.text_range().contains_range(at));
    args.items
        .into_iter()
        .rfind(|a| {
            a.name.as_deref() == Some(name) && (!inside || a.node.text_range().end() <= at.start())
        })
        .map(|a| Binding {
            at: a.node.text_range(),
            value: constant.then_some(a.value),
            top_level: false,
        })
}

/// How many times the file uses a variable.
fn uses(root: &SyntaxNode, name: &str, binding: &Binding) -> usize {
    root.descendants()
        .filter(|n| n.kind() == NAME_REF && declared_name(n).as_deref() == Some(name))
        .filter(|n| {
            // `name(…)` calls a function, which has a name of its own.
            let called = n
                .parent()
                .is_some_and(|p| p.kind() == CALL_EXPR && p.children().next().as_ref() == Some(n));
            !called && resolve(n, name).is_some_and(|b| b.at == binding.at)
        })
        .count()
}

/// Whether the Customizer shows a variable: a literal assigned before the
/// first `{` of the file, not in the `[Hidden]` group. Same rules as
/// `scad-customizer`, which depends on this crate.
fn is_customizer_parameter(doc: &Document<'_>, binding: &Binding) -> bool {
    let literal = |n: &SyntaxNode| n.kind() == LITERAL || literal_number(n).is_some();
    let constant = binding.value.as_ref().is_some_and(|v| {
        literal(v) || (v.kind() == VECTOR_EXPR && v.children().all(|n| literal(&n)))
    });
    if !binding.top_level || !constant {
        return false;
    }
    let assignment = byte_range(binding.at);
    let mut hidden = false;
    let mut offset = 0;
    for token in lex(doc.source) {
        if offset >= assignment.end {
            break;
        }
        match token.kind {
            BLOCK_COMMENT if offset < assignment.start && !token.text.contains('\n') => {
                hidden = token
                    .text
                    .split_once('[')
                    .and_then(|(_, rest)| rest.split_once(']'))
                    .is_some_and(|(group, _)| group.trim() == "Hidden");
            }
            BLOCK_COMMENT | LINE_COMMENT => {}
            _ if token.text.contains('{') => return false,
            _ => {}
        }
        offset += token.text.len();
    }
    !hidden
}
