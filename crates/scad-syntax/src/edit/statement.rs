//! Edits of whole statements: placing, combining, copying, inserting and
//! removing them.

use rowan::TextRange;

use super::argument::{Args, literal_number};
use super::text::{
    Document, byte_range, call_name, declared_name, is_bare_block, is_instantiation,
    module_definition, number, own_tokens, scope_statements, splice, vector,
};
use super::{EditError, TextEdit, is_expr_node};
use crate::SyntaxKind::*;
use crate::{SyntaxNode, parse};

/// A transformation written around a statement.
#[derive(Debug, Clone, PartialEq)]
pub enum Transform {
    Translate([f64; 3]),
    /// Degrees around X, Y and Z, in OpenSCAD's order.
    Rotate([f64; 3]),
    Scale([f64; 3]),
    /// Normal of the mirror plane through the origin.
    Mirror([f64; 3]),
    /// Color name or `#rrggbb`.
    Color(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BooleanOp {
    Union,
    Difference,
    Intersection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
    Z,
}

/// Copies of a statement made with a `for`. The first one stays in place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pattern {
    /// `count` copies in all, each moved by `step` from the previous one.
    Linear { count: u32, step: [f64; 3] },
    /// `count` copies in all around an axis through `center`, spread over
    /// `angle` degrees. A full turn is divided in `count` parts; on a smaller
    /// angle the last copy is at its end.
    Circular {
        count: u32,
        axis: Axis,
        angle: f64,
        center: [f64; 3],
    },
}

impl BooleanOp {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Union => "union",
            Self::Difference => "difference",
            Self::Intersection => "intersection",
        }
    }
}

impl Transform {
    fn name(&self) -> &'static str {
        match self {
            Self::Translate(_) => "translate",
            Self::Rotate(_) => "rotate",
            Self::Scale(_) => "scale",
            Self::Mirror(_) => "mirror",
            Self::Color(_) => "color",
        }
    }

    fn call(&self) -> Result<String, EditError> {
        let argument = match self {
            Self::Translate(v) | Self::Rotate(v) | Self::Scale(v) | Self::Mirror(v) => vector(v)?,
            Self::Color(color) => string_literal(color),
        };
        Ok(format!("{}({argument})", self.name()))
    }

    fn changes_nothing(&self) -> bool {
        match self {
            Self::Translate(v) | Self::Rotate(v) => *v == [0.0; 3],
            Self::Scale(v) => *v == [1.0; 3],
            Self::Mirror(_) | Self::Color(_) => false,
        }
    }
}

fn string_literal(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

// ----------------------------------------------------------- transformations

/// Places a statement with a transformation, applied after those it has.
///
/// When the statement is a `translate` with literal numbers, or is the only
/// thing directly under one, its numbers are updated instead of nesting
/// another; a movement back to zero removes it. The same goes for `scale`,
/// for `rotate` around the same single axis, and for `color`.
pub fn transform_statement(
    source: &str,
    statement: TextRange,
    transform: &Transform,
) -> Result<Vec<TextEdit>, EditError> {
    let doc = Document::open(source)?;
    let node = doc.instantiation(statement)?;
    transform_node(&doc, &node, transform, true)
}

/// `with_parent`: the transformation the statement is under may be changed.
fn transform_node(
    doc: &Document<'_>,
    node: &SyntaxNode,
    transform: &Transform,
    with_parent: bool,
) -> Result<Vec<TextEdit>, EditError> {
    // Also refuses numbers that are not finite.
    let call = transform.call()?;
    if transform.changes_nothing() {
        return Ok(Vec::new());
    }
    let mut outermost = node.clone();
    // A module of the file with this name may do something else.
    if module_definition(&doc.root, transform.name()).is_none() {
        let same = |n: &SyntaxNode| call_name(n).as_deref() == Some(transform.name());
        if same(node)
            && let Some(edits) = merge(doc, node, transform)?
        {
            return Ok(edits);
        }
        // `!` ignores everything around the statement.
        if with_parent
            && !has_root_modifier(node)
            && let Some(parent) = single_child_parent(node)
            && same(&parent)
        {
            if let Some(edits) = merge(doc, &parent, transform)? {
                return Ok(edits);
            }
            // The outermost color wins: a new one must go outside.
            if matches!(transform, Transform::Color(_)) {
                outermost = parent;
            }
        }
    }
    Ok(vec![TextEdit::insert(
        outer_start(&outermost),
        format!("{call} "),
    )])
}

/// Changes the numbers of an existing call. `None` when they are not
/// literals, or when the result is not a call of the same kind.
fn merge(
    doc: &Document<'_>,
    call: &SyntaxNode,
    transform: &Transform,
) -> Result<Option<Vec<TextEdit>>, EditError> {
    let args = Args::of(call);
    let (change, neutral) = match transform {
        Transform::Color(color) => {
            let Some(value) = args.bound("c", &["c", "alpha"]) else {
                return Ok(None);
            };
            let literal = value.kind() == VECTOR_EXPR
                || (value.kind() == LITERAL && own_tokens(&value).any(|t| t.kind() == STRING));
            return Ok(literal.then(|| {
                vec![TextEdit::new(
                    byte_range(value.text_range()),
                    string_literal(color),
                )]
            }));
        }
        Transform::Mirror(_) => return Ok(None),
        Transform::Translate(v) | Transform::Rotate(v) => (*v, 0.0),
        Transform::Scale(v) => (*v, 1.0),
    };
    let rotates = matches!(transform, Transform::Rotate(_));
    let scales = matches!(transform, Transform::Scale(_));
    let value = if rotates {
        // `rotate(a, v)` turns around `v`.
        if args.bound("v", &["a", "v"]).is_some() {
            return Ok(None);
        }
        args.bound("a", &["a", "v"])
    } else {
        args.bound("v", &["v"])
    };
    let Some(value) = value else {
        return Ok(None);
    };
    let combined = |old: f64, change: f64| {
        if scales {
            old * change
        } else if rotates {
            (old + change) % 360.0
        } else {
            old + change
        }
    };

    // A single number: around Z for `rotate`, on every axis for `scale`.
    if let Some(old) = literal_number(&value) {
        let range = byte_range(value.text_range());
        let single = if rotates && change[0] == 0.0 && change[1] == 0.0 {
            Some(combined(old, change[2]))
        } else if scales && change[0] == change[1] && change[1] == change[2] {
            Some(combined(old, change[0]))
        } else {
            None
        };
        return Ok(match single {
            Some(new) => {
                let new_text = number(new)?;
                if new_text == number(neutral)?
                    && let Ok(edits) = unwrap_node(doc, call)
                {
                    return Ok(Some(edits));
                }
                Some(vec![TextEdit::new(range, new_text)])
            }
            None if scales => Some(vec![TextEdit::new(
                range,
                vector(&change.map(|c| combined(old, c)))?,
            )]),
            None => None,
        });
    }

    if value.kind() != VECTOR_EXPR {
        return Ok(None);
    }
    let elements: Vec<SyntaxNode> = value.children().collect();
    if !(2..=3).contains(&elements.len()) || !elements.iter().all(|e| is_expr_node(e.kind())) {
        return Ok(None);
    }
    // The missing third number of `[x, y]`.
    let mut old = [Some(neutral); 3];
    for (slot, element) in old.iter_mut().zip(&elements) {
        *slot = literal_number(element);
    }
    let changed: Vec<usize> = (0..3).filter(|&i| change[i] != neutral).collect();
    // Rotations add up only around one axis.
    if rotates
        && (changed.len() != 1 || (0..3).any(|i| !changed.contains(&i) && old[i] != Some(0.0)))
    {
        return Ok(None);
    }
    let mut edits = Vec::new();
    let mut all_neutral = true;
    for (i, value) in old.into_iter().enumerate() {
        let new_text = match value {
            Some(value) if changed.contains(&i) => number(combined(value, change[i]))?,
            Some(value) => number(value)?,
            None if changed.contains(&i) => return Ok(None),
            None => {
                all_neutral = false;
                continue;
            }
        };
        all_neutral &= new_text == number(neutral)?;
        if !changed.contains(&i) {
            continue;
        }
        match elements.get(i) {
            Some(element) => {
                edits.push(TextEdit::new(byte_range(element.text_range()), new_text));
            }
            None => edits.push(TextEdit::insert(
                elements[elements.len() - 1].text_range().end().into(),
                format!(", {new_text}"),
            )),
        }
    }
    if all_neutral && let Ok(edits) = unwrap_node(doc, call) {
        return Ok(Some(edits));
    }
    Ok(Some(edits))
}

/// Removes the outer call of a statement and keeps the statement under it:
/// the opposite of [`transform_statement`] and [`wrap_in_boolean`].
pub fn unwrap_statement(source: &str, statement: TextRange) -> Result<Vec<TextEdit>, EditError> {
    let doc = Document::open(source)?;
    let node = doc.instantiation(statement)?;
    unwrap_node(&doc, &node)
}

fn unwrap_node(doc: &Document<'_>, call: &SyntaxNode) -> Result<Vec<TextEdit>, EditError> {
    if call.kind() != MODULE_CALL {
        return Err(EditError::NotAStatement);
    }
    let mut children = call
        .children()
        .filter(|n| n.kind() == BLOCK || is_instantiation(n));
    let block = children.next();
    let child = match &block {
        Some(b) if b.kind() == BLOCK => {
            let mut statements = b.children();
            let first = statements.next();
            first.filter(|_| statements.next().is_none())
        }
        other => other.clone(),
    };
    let Some(child) = child.filter(is_instantiation) else {
        return Err(EditError::Refused(
            "the call does not contain exactly one object".into(),
        ));
    };
    let start = after_modifiers(call);
    let child_start = usize::from(child.text_range().start());
    let call_end = usize::from(call.text_range().end());
    let in_block = block.is_some_and(|b| b.kind() == BLOCK);
    let tail = doc.tail(&child);
    // Without a block the comment after the child is after the call too.
    let child_end = if in_block { tail.end } else { call_end };
    if doc.has_comment(start..child_start) || doc.has_comment(child_end..call_end) {
        return Err(EditError::Refused(
            "comments inside the call would be lost".into(),
        ));
    }
    if in_block && tail.line_comment && !doc.tail(call).ends_line {
        return Err(EditError::Refused(
            "the code after the call would end up in a comment".into(),
        ));
    }
    let mut edits = vec![TextEdit::delete(start..child_start)];
    if doc.line_start(child_start) != doc.line_start(start) {
        edits.extend(doc.reindent(
            child_start..child_end,
            doc.line_indent(child_start),
            doc.line_indent(start),
        ));
    }
    if child_end < call_end {
        edits.push(TextEdit::delete(child_end..call_end));
    }
    Ok(edits)
}

// -------------------------------------------------------- boolean operations

/// Puts a statement in the block of a boolean operation, followed by other
/// statements: `difference() { statement others }`.
pub fn wrap_in_boolean(
    source: &str,
    statement: TextRange,
    op: BooleanOp,
    others: &[&str],
) -> Result<Vec<TextEdit>, EditError> {
    let doc = Document::open(source)?;
    let node = doc.instantiation(statement)?;
    let inner = inner_indent(&doc, &node);
    let after = others
        .iter()
        .map(|code| doc.snippet(code, &inner))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(enclose(
        &doc,
        &node,
        outer_start(&node),
        &format!("{}() {{", op.name()),
        &[],
        &after,
    ))
}

/// Moves statements of one block together in a boolean operation, at the
/// position of the one that comes first in the text. The order given is kept:
/// for a difference, the others are subtracted from the first.
pub fn combine_statements(
    source: &str,
    statements: &[TextRange],
    op: BooleanOp,
) -> Result<Vec<TextEdit>, EditError> {
    let doc = Document::open(source)?;
    let nodes = statements
        .iter()
        .map(|range| doc.instantiation(*range))
        .collect::<Result<Vec<_>, _>>()?;
    let Some(place) = (0..nodes.len()).min_by_key(|&i| nodes[i].text_range().start()) else {
        return Err(EditError::Refused("no object to combine".into()));
    };
    let anchor = &nodes[place];
    if nodes.len() < 2 || (1..nodes.len()).any(|i| nodes[..i].contains(&nodes[i])) {
        return Err(EditError::Refused(
            "at least two different objects are needed".into(),
        ));
    }
    let block = anchor
        .parent()
        .filter(|p| matches!(p.kind(), SOURCE_FILE | BLOCK));
    if block.is_none() || nodes.iter().any(|n| n.parent() != block) {
        return Err(EditError::NotInOneBlock);
    }

    let inner = inner_indent(&doc, anchor);
    let mut edits = Vec::new();
    let mut texts = Vec::with_capacity(nodes.len());
    for (i, node) in nodes.iter().enumerate() {
        if i == place {
            texts.push(String::new());
            continue;
        }
        texts.push(moved_text(&doc, node, &inner)?);
        edits.push(TextEdit::delete(removal(&doc, node, doc.lead(node))));
    }
    // `!` on one of the objects now applies to the result.
    let root = if !has_root_modifier(anchor) && nodes.iter().any(has_root_modifier) {
        "!"
    } else {
        ""
    };
    edits.extend(enclose(
        &doc,
        anchor,
        outer_start(anchor),
        &format!("{root}{}() {{", op.name()),
        &texts[..place],
        &texts[place + 1..],
    ));
    Ok(edits)
}

/// Text of a statement that moves elsewhere, with the comments that belong
/// to it and without a `!`.
fn moved_text(doc: &Document<'_>, node: &SyntaxNode, indent: &str) -> Result<String, EditError> {
    let start = usize::from(node.text_range().start());
    let range = doc.lead(node)..doc.tail(node).end;
    let mut edits = doc.reindent(range.clone(), doc.line_indent(start), indent);
    if has_root_modifier(node) {
        edits.push(TextEdit::delete(start..after_modifiers(node)));
    }
    splice(doc.source, range, &edits)
}

/// Puts `node` in a block opened by `header` at `start`, between other
/// statements already indented for it.
fn enclose(
    doc: &Document<'_>,
    node: &SyntaxNode,
    start: usize,
    header: &str,
    before: &[String],
    after: &[String],
) -> Vec<TextEdit> {
    let eol = doc.eol;
    let outer = doc.line_indent(start);
    let inner = inner_indent(doc, node);
    let end = doc.tail(node).end;

    let mut opening = format!("{header}{eol}{inner}");
    for text in before {
        opening.push_str(&format!("{text}{eol}{inner}"));
    }
    let mut closing = String::new();
    for text in after {
        closing.push_str(&format!("{eol}{inner}{text}"));
    }
    closing.push_str(&format!("{eol}{outer}}}"));

    let mut edits = vec![TextEdit::insert(start, opening)];
    edits.extend(doc.reindent(start..end, outer, &inner));
    edits.push(TextEdit::insert(end, closing));
    edits
}

fn inner_indent(doc: &Document<'_>, node: &SyntaxNode) -> String {
    let start = node.text_range().start().into();
    format!("{}{}", doc.line_indent(start), doc.unit)
}

// -------------------------------------------- insertion, copies and removal

/// Inserts code after a statement, on lines of its own when possible.
/// `statement` can also be a definition or an assignment.
pub fn insert_statement_after(
    source: &str,
    statement: TextRange,
    code: &str,
) -> Result<Vec<TextEdit>, EditError> {
    let doc = Document::open(source)?;
    let node = doc.statement(statement)?;
    let start = usize::from(node.text_range().start());
    if !in_block(&node) {
        // The only child of a call, an `if` or a module needs a block.
        let text = doc.snippet(code, &inner_indent(&doc, &node))?;
        return Ok(enclose(&doc, &node, start, "{", &[], &[text]));
    }
    let text = doc.snippet(code, doc.line_indent(start))?;
    Ok(vec![insertion_after(&doc, &node, &text)])
}

/// `text` is already indented like the line of `node`.
pub(super) fn insertion_after(doc: &Document<'_>, node: &SyntaxNode, text: &str) -> TextEdit {
    let indent = doc.line_indent(node.text_range().start().into());
    let tail = doc.tail(node);
    let eol = doc.eol;
    if tail.ends_line {
        TextEdit::insert(tail.end, format!("{eol}{indent}{text}"))
    } else if text.contains('\n') || text.contains("//") {
        TextEdit::insert(tail.end, format!("{eol}{indent}{text}{eol}{indent}"))
    } else {
        TextEdit::insert(tail.end, format!(" {text}"))
    }
}

/// Appends code at the end of the file.
pub fn insert_at_end(source: &str, code: &str) -> Result<Vec<TextEdit>, EditError> {
    let doc = Document::open(source)?;
    let text = doc.snippet(code, "")?;
    Ok(vec![at_end(&doc, &text)])
}

fn at_end(doc: &Document<'_>, text: &str) -> TextEdit {
    let end = doc.source.len();
    let eol = doc.eol;
    let before = if doc.line_start(end) == end { "" } else { eol };
    TextEdit::insert(end, format!("{before}{text}{eol}"))
}

/// Copies a statement right after itself, with an optional transformation on
/// the copy.
///
/// Where one more object would change the meaning of the code (the first
/// child of a `difference`, a child of an `intersection` or of a module of the
/// user), the object and its copy are put in a `union`.
pub fn duplicate_statement(
    source: &str,
    statement: TextRange,
    placement: Option<&Transform>,
) -> Result<Vec<TextEdit>, EditError> {
    let doc = Document::open(source)?;
    let node = doc.instantiation(statement)?;
    let root = has_root_modifier(&node);
    let start = outer_start(&node);
    let end = usize::from(node.text_range().end());

    let mut copy_edits = match placement {
        Some(transform) => transform_node(&doc, &node, transform, false)?,
        None => Vec::new(),
    };
    let plain = !root && in_block(&node) && takes_more_objects(&doc, &node);
    if plain {
        let copy = splice(doc.source, start..end, &copy_edits)?;
        return Ok(vec![insertion_after(&doc, &node, &copy)]);
    }
    let outer = doc.line_indent(start);
    let inner = inner_indent(&doc, &node);
    let indentation = doc.reindent(start..end, outer, &inner);
    // A removed `translate` may already move the lines of the copy.
    if copy_edits.iter().any(|e| {
        indentation
            .iter()
            .any(|i| e.range.contains_inclusive(i.range.start()))
    }) {
        return Err(EditError::Refused(
            "the copy cannot be written automatically here".into(),
        ));
    }
    copy_edits.extend(indentation);
    let copy = splice(doc.source, start..end, &copy_edits)?;
    let header = if !root && takes_more_objects(&doc, &node) {
        "{"
    } else {
        "union() {"
    };
    Ok(enclose(&doc, &node, start, header, &[], &[copy]))
}

/// Repeats a statement with a `for`, in a line or around an axis.
pub fn repeat_statement(
    source: &str,
    statement: TextRange,
    pattern: &Pattern,
) -> Result<Vec<TextEdit>, EditError> {
    let doc = Document::open(source)?;
    let node = doc.instantiation(statement)?;
    let index = free_name(&node);
    let (count, placement) = match *pattern {
        Pattern::Linear { count, step } => {
            let steps = step
                .iter()
                .map(|s| multiple(&index, *s))
                .collect::<Result<Vec<_>, _>>()?;
            (count, format!("translate([{}])", steps.join(", ")))
        }
        Pattern::Circular {
            count,
            axis,
            angle,
            center,
        } => {
            let full_turn = angle.abs() == 360.0;
            let parts = if full_turn {
                count
            } else {
                count.saturating_sub(1)
            };
            let step = angle / f64::from(parts.max(1));
            // `i * 360 / 7` rather than `i * 51.428571`.
            let turn = if (step * 1000.0 - (step * 1000.0).round()).abs() < 1e-9 {
                multiple(&index, step)?
            } else {
                format!("{index} * {} / {parts}", number(angle)?)
            };
            let turn = match axis {
                Axis::X => format!("rotate([{turn}, 0, 0])"),
                Axis::Y => format!("rotate([0, {turn}, 0])"),
                Axis::Z => format!("rotate([0, 0, {turn}])"),
            };
            let placement = if center == [0.0; 3] {
                turn
            } else {
                format!(
                    "translate({}) {turn} translate({})",
                    vector(&center)?,
                    vector(&center.map(|c| -c))?
                )
            };
            (count, placement)
        }
    };
    if count < 2 {
        return Err(EditError::Refused(
            "a pattern needs at least two copies".into(),
        ));
    }
    Ok(vec![TextEdit::insert(
        outer_start(&node),
        format!("for ({index} = [0:{}]) {placement} ", count - 1),
    )])
}

/// `i * 10`, `i`, `-i` or `0`.
fn multiple(index: &str, step: f64) -> Result<String, EditError> {
    let step = number(step)?;
    Ok(match step.as_str() {
        "0" => "0".to_string(),
        "1" => index.to_string(),
        "-1" => format!("-{index}"),
        _ => format!("{index} * {step}"),
    })
}

/// A loop variable the statement does not use.
fn free_name(node: &SyntaxNode) -> String {
    let used: Vec<String> = node
        .descendants_with_tokens()
        .filter_map(crate::SyntaxElement::into_token)
        .filter(|t| t.kind() == IDENT)
        .map(|t| t.text().to_string())
        .collect();
    let free = |name: &String| !used.contains(name);
    ["i", "j", "k", "n"]
        .iter()
        .map(|name| (*name).to_string())
        .find(free)
        .or_else(|| (1..=used.len() + 1).map(|n| format!("i{n}")).find(free))
        .unwrap_or_else(|| "copy_index".to_string())
}

/// Calls that only place or group what is under them: without children they
/// are useless.
const WRAPPERS: &[&str] = &[
    "translate",
    "rotate",
    "scale",
    "mirror",
    "multmatrix",
    "color",
    "resize",
    "offset",
    "hull",
    "minkowski",
    "linear_extrude",
    "rotate_extrude",
    "projection",
    "render",
    "fill",
    "group",
    "union",
    "difference",
    "intersection",
    "for",
    "intersection_for",
    "let",
];

/// Removes a statement and the comment at the end of its line. Calls left
/// with nothing under them (`translate(…)`, an `if` without `else`) go too.
pub fn remove_statement(source: &str, statement: TextRange) -> Result<Vec<TextEdit>, EditError> {
    let doc = Document::open(source)?;
    let mut node = doc.instantiation(statement)?;
    while let Some(parent) = single_child_parent(&node) {
        let useless = match call_name(&parent) {
            Some(name) => {
                WRAPPERS.contains(&name.as_str()) && module_definition(&doc.root, &name).is_none()
            }
            None => !own_tokens(&parent).any(|t| t.kind() == ELSE_KW),
        };
        // Comments in a block may be about something else.
        let commented = node
            .parent()
            .is_some_and(|b| b.kind() == BLOCK && doc.has_comment(byte_range(b.text_range())));
        if !useless || commented {
            break;
        }
        node = parent;
    }
    if !in_block(&node) {
        // The body of a module, or of an `if` with `else`.
        return Ok(vec![TextEdit::new(byte_range(node.text_range()), ";")]);
    }
    if is_difference_base(&node) && object_count(&node) > 1 {
        return Err(EditError::Refused(
            "the other objects of the difference() are subtracted from this one: \
             remove the whole difference() instead"
                .into(),
        ));
    }
    let start = usize::from(node.text_range().start());
    Ok(vec![TextEdit::delete(removal(&doc, &node, start))])
}

/// What to delete to remove `node`, from `lead` (the statement or the
/// comments above it): whole lines when nothing else is on them.
fn removal(doc: &Document<'_>, node: &SyntaxNode, lead: usize) -> std::ops::Range<usize> {
    let tail = doc.tail(node);
    let line = doc.line_start(lead);
    if !doc.starts_line(lead) {
        // Also the blanks before it, but not those at the end of the line.
        let before = &doc.source[line..lead];
        let start = line + before.trim_end_matches([' ', '\t']).len();
        return start..tail.end;
    }
    if !tail.ends_line {
        return lead..tail.end;
    }
    let end = match doc.source[tail.end..].find('\n') {
        Some(newline) => tail.end + newline + 1,
        None => doc.source.len(),
    };
    line..end
}

/// Adds the definition of a module at the end of the file, unless the file
/// already has one with that name and the same parameters.
pub fn add_module(source: &str, definition: &str) -> Result<Vec<TextEdit>, EditError> {
    let doc = Document::open(source)?;
    let invalid = || EditError::InvalidSnippet {
        code: definition.to_string(),
    };
    let text = doc.snippet(definition, "")?;
    let parsed = parse(definition).syntax();
    let mut statements = parsed.children();
    let module = statements
        .next()
        .filter(|n| n.kind() == MODULE_DEF)
        .ok_or_else(invalid)?;
    if statements.next().is_some() {
        return Err(invalid());
    }
    let name = declared_name(&module).ok_or_else(invalid)?;
    let existing = scope_statements(&doc.root)
        .into_iter()
        .rfind(|n| n.kind() == MODULE_DEF && declared_name(n).as_deref() == Some(name.as_str()));
    if let Some(existing) = existing {
        return if parameters(&existing) == parameters(&module) {
            Ok(Vec::new())
        } else {
            Err(EditError::Refused(format!(
                "the file already has a different module '{name}'"
            )))
        };
    }
    let mut edit = at_end(&doc, &text);
    if !doc.source.trim().is_empty() {
        edit.new_text.insert_str(0, doc.eol);
    }
    Ok(vec![edit])
}

/// The parameters of a definition, without blanks and comments.
fn parameters(definition: &SyntaxNode) -> String {
    definition
        .children()
        .filter(|n| n.kind() == PARAM_LIST)
        .flat_map(|list| list.descendants_with_tokens())
        .filter_map(crate::SyntaxElement::into_token)
        .filter(|t| !t.kind().is_trivia())
        .map(|t| t.text().to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

// ------------------------------------------------------------------ context

pub(super) fn has_root_modifier(node: &SyntaxNode) -> bool {
    own_tokens(node)
        .take_while(|t| matches!(t.kind(), BANG | HASH | PERCENT | STAR))
        .any(|t| t.kind() == BANG)
}

/// Offset of the name of the module, after the modifier characters.
pub(super) fn after_modifiers(node: &SyntaxNode) -> usize {
    own_tokens(node)
        .find(|t| !matches!(t.kind(), BANG | HASH | PERCENT | STAR))
        .map_or(node.text_range().start(), |t| t.text_range().start())
        .into()
}

/// Where a call around the statement begins. Modifier characters stay next to
/// the statement, but `!` must stay outside: it shows only what is under
/// it, so the new call would have no effect.
fn outer_start(node: &SyntaxNode) -> usize {
    if has_root_modifier(node) {
        after_modifiers(node)
    } else {
        node.text_range().start().into()
    }
}

/// Whether other statements can be written next to this one.
fn in_block(node: &SyntaxNode) -> bool {
    node.parent()
        .is_some_and(|p| matches!(p.kind(), SOURCE_FILE | BLOCK))
}

/// The call or `if` that `node` is the only thing under, with or without
/// braces.
fn single_child_parent(node: &SyntaxNode) -> Option<SyntaxNode> {
    let parent = node.parent()?;
    let owner = if parent.kind() == BLOCK {
        if parent.children().count() != 1 {
            return None;
        }
        parent.parent()?
    } else {
        parent
    };
    is_instantiation(&owner).then_some(owner)
}

/// The block that holds `node`, through those that only group statements.
fn enclosing_block(node: &SyntaxNode) -> Option<SyntaxNode> {
    let mut block = node.parent()?;
    while is_bare_block(&block) {
        block = block.parent()?;
    }
    Some(block)
}

/// The objects next to `node` and itself.
fn siblings(node: &SyntaxNode) -> Vec<SyntaxNode> {
    enclosing_block(node)
        .filter(|b| matches!(b.kind(), SOURCE_FILE | BLOCK))
        .map(|b| scope_statements(&b))
        .unwrap_or_default()
        .into_iter()
        .filter(|n| {
            is_instantiation(n) && !matches!(call_name(n).as_deref(), Some("echo" | "assert"))
        })
        .collect()
}

fn object_count(node: &SyntaxNode) -> usize {
    siblings(node).len()
}

/// Whether the other objects around `node` are subtracted from it.
fn is_difference_base(node: &SyntaxNode) -> bool {
    enclosing_block(node)
        .and_then(|b| b.parent())
        .is_some_and(|p| call_name(&p).as_deref() == Some("difference"))
        && siblings(node).first() == Some(node)
}

/// Whether one more object next to `node` is just added to the model (or
/// subtracted from it, if `node` is).
fn takes_more_objects(doc: &Document<'_>, node: &SyntaxNode) -> bool {
    let Some(parent) = enclosing_block(node) else {
        return true;
    };
    let owner = match parent.kind() {
        BLOCK => parent.parent(),
        _ => Some(parent),
    };
    match owner.as_ref().and_then(call_name).as_deref() {
        // The file, a module or an `if`.
        None => true,
        Some("difference") => in_block(node) && !is_difference_base(node),
        Some("intersection" | "intersection_for" | "minkowski") => false,
        Some(name) => WRAPPERS.contains(&name) && module_definition(&doc.root, name).is_none(),
    }
}
