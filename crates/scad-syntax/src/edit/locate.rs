//! Finding statements around, inside and next to another one, and what
//! changed between two versions of a text. Nothing here changes code.

use rowan::TextRange;

use super::text::{Document, call_name, is_instantiation, module_definition, text_range};
use super::{EditError, TextEdit};
use crate::SyntaxKind::BLOCK;
use crate::{SyntaxNode, parse};

/// A statement found by [`nested_calls`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NestedCall {
    /// Name of the built-in module it calls (or of one from another file).
    /// `None` for an `if`, and for modules defined in this file.
    pub name: Option<String>,
    pub range: TextRange,
}

/// The statement and, as long as it is a call with exactly one object under
/// it, the statement inside: `translate(…) rotate(…) cube(1);` gives the three
/// calls, outermost first.
pub fn nested_calls(source: &str, statement: TextRange) -> Result<Vec<NestedCall>, EditError> {
    let doc = Document::open(source)?;
    let mut node = doc.instantiation(statement)?;
    let mut calls = Vec::new();
    loop {
        calls.push(NestedCall {
            name: call_name(&node).filter(|name| module_definition(&doc.root, name).is_none()),
            range: node.text_range(),
        });
        match only_child(&node) {
            Some(child) => node = child,
            None => return Ok(calls),
        }
    }
}

/// The only object under a call, with or without braces.
fn only_child(call: &SyntaxNode) -> Option<SyntaxNode> {
    let mut children = call
        .children()
        .filter(|n| n.kind() == BLOCK || is_instantiation(n));
    let first = children.next()?;
    if children.next().is_some() {
        return None;
    }
    if first.kind() != BLOCK {
        return Some(first);
    }
    let mut statements = first.children();
    let child = statements.next()?;
    (statements.next().is_none() && is_instantiation(&child)).then_some(child)
}

/// The call or `if` a statement is directly under.
pub fn statement_around(source: &str, statement: TextRange) -> Option<TextRange> {
    let doc = Document::open(source).ok()?;
    let mut owner = doc.instantiation(statement).ok()?.parent()?;
    while owner.kind() == BLOCK {
        owner = owner.parent()?;
    }
    is_instantiation(&owner).then(|| owner.text_range())
}

/// The object written after a statement in the same block.
pub fn statement_after(source: &str, statement: TextRange) -> Option<TextRange> {
    let doc = Document::open(source).ok()?;
    let mut next = doc.instantiation(statement).ok()?.next_sibling();
    while let Some(node) = next {
        if is_instantiation(&node) {
            return Some(node.text_range());
        }
        next = node.next_sibling();
    }
    None
}

/// The last object in the braces of a call of the built-in module `call`, where
/// one more can be added. `None` when the statement is not such a call.
pub fn last_object_in(source: &str, statement: TextRange, call: &str) -> Option<TextRange> {
    let doc = Document::open(source).ok()?;
    let node = doc.instantiation(statement).ok()?;
    if call_name(&node).as_deref() != Some(call) || module_definition(&doc.root, call).is_some() {
        return None;
    }
    let block = node.children().find(|n| n.kind() == BLOCK)?;
    let last = block.children().filter(is_instantiation).last()?;
    Some(last.text_range())
}

/// The last object at the top level of a file.
pub fn last_statement(source: &str) -> Option<TextRange> {
    let root = parse(source).syntax();
    let last = root.children().filter(is_instantiation).last()?;
    Some(last.text_range())
}

/// The difference between two versions of a text as one replacement, to
/// follow code through changes made by hand with [`super::map_range`].
/// Empty when the texts are equal.
pub fn text_change(old: &str, new: &str) -> Vec<TextEdit> {
    if old == new {
        return Vec::new();
    }
    let start: usize = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum();
    let same_end: usize = old[start..]
        .chars()
        .rev()
        .zip(new[start..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum();
    vec![TextEdit {
        range: text_range(start..old.len() - same_end),
        new_text: new[start..new.len() - same_end].to_string(),
    }]
}
