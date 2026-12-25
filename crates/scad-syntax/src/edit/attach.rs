//! Adding pieces to an object: into the boolean operation it is already in when
//! there is one, so that repeated changes do not nest one inside the other.

use rowan::TextRange;

use super::statement::{
    BooleanOp, after_modifiers, has_root_modifier, insertion_after, wrap_in_boolean,
};
use super::text::{Document, call_name, is_instantiation, module_definition, own_tokens};
use super::{EditError, TextEdit};
use crate::SyntaxKind::*;
use crate::SyntaxNode;

/// Subtracts other objects from a statement (or adds them to it, for a union).
///
/// They go at the end of the block when the statement is such an operation, or
/// is what the operation around it applies to; otherwise a new one is written
/// around the statement, like [`wrap_in_boolean`].
pub fn attach_to_statement(
    source: &str,
    statement: TextRange,
    op: BooleanOp,
    others: &[&str],
) -> Result<Vec<TextEdit>, EditError> {
    let doc = Document::open(source)?;
    let node = doc.instantiation(statement)?;
    let own = operation_block(&doc, &node, op);
    let Some(block) = own.or_else(|| block_around(&doc, &node, op)) else {
        return wrap_in_boolean(source, statement, op, others);
    };
    let Some(last) = block.children().filter(is_instantiation).last() else {
        return wrap_in_boolean(source, statement, op, others);
    };
    let indent = doc.line_indent(last.text_range().start().into());
    let texts = others
        .iter()
        .map(|code| doc.snippet(code, indent))
        .collect::<Result<Vec<_>, _>>()?;
    if texts.is_empty() {
        return Ok(Vec::new());
    }
    let text = texts.join(&format!("{}{indent}", doc.eol));
    Ok(vec![insertion_after(&doc, &last, &text)])
}

/// Writes calls between a call and what is under it: `linear_extrude(5) @
/// square(2);`.
pub fn wrap_children(
    source: &str,
    statement: TextRange,
    calls: &str,
) -> Result<Vec<TextEdit>, EditError> {
    let doc = Document::open(source)?;
    let node = doc.instantiation(statement)?;
    check_calls(&doc, calls)?;
    let child = node
        .children()
        .find(|n| n.kind() == BLOCK || is_instantiation(n))
        .ok_or_else(|| EditError::Refused("there is nothing under the call".into()))?;
    Ok(vec![TextEdit::insert(
        child.text_range().start().into(),
        format!("{calls} "),
    )])
}

/// Writes calls around a statement: `linear_extrude(5) square(2);`. Its
/// modifier characters go to the first of them, since what they show is now the
/// result.
pub fn wrap_in_calls(
    source: &str,
    statement: TextRange,
    calls: &str,
) -> Result<Vec<TextEdit>, EditError> {
    let doc = Document::open(source)?;
    let node = doc.instantiation(statement)?;
    check_calls(&doc, calls)?;
    Ok(vec![TextEdit::insert(
        after_modifiers(&node),
        format!("{calls} "),
    )])
}

/// The calls must be complete once something is under them.
fn check_calls(doc: &Document<'_>, calls: &str) -> Result<(), EditError> {
    doc.snippet(&format!("{calls} cube();"), "").map(|_| ())
}

/// The block of a call of the built-in boolean operation.
fn operation_block(doc: &Document<'_>, call: &SyntaxNode, op: BooleanOp) -> Option<SyntaxNode> {
    let same = call_name(call).as_deref() == Some(op.name())
        && module_definition(&doc.root, op.name()).is_none();
    // The objects of an intersection each remove something from the others.
    if !same || op == BooleanOp::Intersection {
        return None;
    }
    call.children().find(|n| n.kind() == BLOCK)
}

/// The block of the operation around a statement, when one more object in it
/// acts on the statement.
fn block_around(doc: &Document<'_>, node: &SyntaxNode, op: BooleanOp) -> Option<SyntaxNode> {
    // `!`, `%` and `*` take the statement out of the operation.
    let taken_out = has_root_modifier(node)
        || own_tokens(node)
            .take_while(|t| matches!(t.kind(), BANG | HASH | PERCENT | STAR))
            .any(|t| t.kind() != HASH);
    let block = node.parent().filter(|p| p.kind() == BLOCK && !taken_out)?;
    if operation_block(doc, &block.parent()?, op).as_ref() != Some(&block) {
        return None;
    }
    let first = block.children().find(is_instantiation);
    (op != BooleanOp::Difference || first.as_ref() == Some(node)).then_some(block)
}
