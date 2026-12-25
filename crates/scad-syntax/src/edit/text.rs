//! Replacements in the source text, and what every edit needs to know about
//! the file being changed (indentation, line endings, comments).

use std::ops::Range;

use rowan::TextRange;

use super::EditError;
use crate::SyntaxKind::*;
use crate::{SyntaxElement, SyntaxNode, SyntaxToken, parse};

/// One replacement in a source text. An empty range is an insertion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub range: TextRange,
    pub new_text: String,
}

impl TextEdit {
    pub(super) fn new(range: Range<usize>, new_text: impl Into<String>) -> Self {
        Self {
            range: text_range(range),
            new_text: new_text.into(),
        }
    }

    pub(super) fn insert(offset: usize, new_text: impl Into<String>) -> Self {
        Self::new(offset..offset, new_text)
    }

    pub(super) fn delete(range: Range<usize>) -> Self {
        Self::new(range, "")
    }
}

/// Applies edits computed on `source`, all in one step, and checks that the
/// result still parses.
///
/// The edits may come from several functions of this module and be in any
/// order. Insertions at the same position keep the order of the list. The same
/// replacement listed twice is applied once (two sizes given by the same
/// variable, changed by the same amount). Other overlaps are an error.
pub fn apply_edits(source: &str, edits: &[TextEdit]) -> Result<String, EditError> {
    let out = splice(source, 0..source.len(), edits)?;
    let parsed = parse(&out);
    if parsed.errors().is_empty() {
        Ok(out)
    } else {
        Err(EditError::ResultHasSyntaxErrors(parsed.errors().to_vec()))
    }
}

/// Where the code at `range` is after `edits` have been applied: text
/// inserted right before or right after it is not part of it. `None` when the
/// code was replaced or removed.
pub fn map_range(range: TextRange, edits: &[TextEdit]) -> Option<TextRange> {
    let mut start = i64::from(u32::from(range.start()));
    let mut end = i64::from(u32::from(range.end()));
    for edit in in_order(edits) {
        let grown = edit.new_text.len() as i64 - i64::from(u32::from(edit.range.len()));
        if edit.range.end() <= range.start() {
            start += grown;
            end += grown;
        } else if edit.range.start() >= range.end() {
            // After it: nothing moves.
        } else if range.contains_range(edit.range) && edit.range != range {
            end += grown;
        } else {
            return None;
        }
    }
    let start = usize::try_from(start).ok()?;
    let end = usize::try_from(end).ok()?;
    (start <= end).then(|| text_range(start..end))
}

/// Writes a number like a person would: at most six decimals (a millionth of
/// a millimeter), without trailing zeros, exponent or negative zero. The noise of
/// floating-point arithmetic disappears: `12.499999999999998` is `12.5`.
/// Numbers that are not finite are written `undef`.
pub fn format_number(value: f64) -> String {
    if !value.is_finite() {
        return "undef".to_string();
    }
    // Beyond this size a double has no more than six decimals anyway.
    let rounded = if value.abs() < 1e9 {
        (value * 1e6).round() / 1e6
    } else {
        value
    };
    // `-0` would be written with its sign.
    if rounded == 0.0 {
        "0".to_string()
    } else {
        rounded.to_string()
    }
}

/// [`format_number`], refusing what is not a number.
pub(super) fn number(value: f64) -> Result<String, EditError> {
    if value.is_finite() {
        Ok(format_number(value))
    } else {
        Err(EditError::NotFinite)
    }
}

/// `[1, 2.5, 3]`.
pub(super) fn vector(values: &[f64]) -> Result<String, EditError> {
    let items = values
        .iter()
        .map(|v| number(*v))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(format!("[{}]", items.join(", ")))
}

pub(super) fn text_range(range: Range<usize>) -> TextRange {
    TextRange::new((range.start as u32).into(), (range.end as u32).into())
}

pub(super) fn byte_range(range: TextRange) -> Range<usize> {
    usize::from(range.start())..usize::from(range.end())
}

/// Edits sorted by position, without the repeated replacements.
fn in_order(edits: &[TextEdit]) -> Vec<&TextEdit> {
    let mut sorted: Vec<&TextEdit> = edits.iter().collect();
    // Stable: insertions at the same position keep their order.
    sorted.sort_by_key(|e| (e.range.start(), e.range.end()));
    sorted.dedup_by(|a, b| a == b && !a.range.is_empty());
    sorted
}

/// The part `within` of `source` with `edits` (all inside it) applied.
pub(super) fn splice(
    source: &str,
    within: Range<usize>,
    edits: &[TextEdit],
) -> Result<String, EditError> {
    let mut out = String::with_capacity(within.len());
    let mut cursor = within.start;
    for edit in in_order(edits) {
        let range = byte_range(edit.range);
        if range.start < cursor || range.end > within.end {
            return Err(EditError::OverlappingEdits);
        }
        let kept = source
            .get(cursor..range.start)
            .ok_or(EditError::OverlappingEdits)?;
        out.push_str(kept);
        out.push_str(&edit.new_text);
        cursor = range.end;
    }
    let rest = source
        .get(cursor..within.end)
        .ok_or(EditError::OverlappingEdits)?;
    out.push_str(rest);
    Ok(out)
}

/// What follows a statement on its last line.
#[derive(Debug, Clone, Copy)]
pub(super) struct Tail {
    /// End of the statement, or of the comment on the same line.
    pub end: usize,
    /// Only blanks and comments follow on the line.
    pub ends_line: bool,
    /// The included comment is a `//` one: nothing can follow it.
    pub line_comment: bool,
}

/// A parsed file, ready to be edited.
pub(super) struct Document<'a> {
    pub source: &'a str,
    pub root: SyntaxNode,
    /// Line ending used by the file.
    pub eol: &'static str,
    /// One level of indentation, as the file writes it.
    pub unit: String,
}

impl<'a> Document<'a> {
    /// Refuses files with syntax errors: their tree cannot be trusted.
    pub fn open(source: &'a str) -> Result<Self, EditError> {
        let parsed = parse(source);
        if !parsed.errors().is_empty() {
            return Err(EditError::SourceHasSyntaxErrors(parsed.errors().to_vec()));
        }
        let root = parsed.syntax();
        let unit = indent_unit(source, &root);
        Ok(Self {
            source,
            root,
            eol: if source.contains("\r\n") {
                "\r\n"
            } else {
                "\n"
            },
            unit,
        })
    }

    /// The instantiated statement (`cube(1);`, `if (a) …`) at exactly this
    /// range, which is what `SourceRef` and `Statement::span` hold.
    pub fn instantiation(&self, range: TextRange) -> Result<SyntaxNode, EditError> {
        self.root
            .descendants()
            .find(|n| is_instantiation(n) && n.text_range() == range)
            .ok_or(EditError::NotAStatement)
    }

    /// Any statement at exactly this range, definitions included.
    pub fn statement(&self, range: TextRange) -> Result<SyntaxNode, EditError> {
        self.root
            .descendants()
            .find(|n| {
                n.text_range() == range
                    && (is_instantiation(n)
                        || matches!(
                            n.kind(),
                            ASSIGNMENT | MODULE_DEF | FUNCTION_DEF | INCLUDE_STMT | USE_STMT
                        ))
            })
            .ok_or(EditError::NotAStatement)
    }

    pub fn line_start(&self, offset: usize) -> usize {
        line_start(self.source, offset)
    }

    /// Blanks at the beginning of the line of `offset`.
    pub fn line_indent(&self, offset: usize) -> &'a str {
        line_indent(self.source, offset)
    }

    /// Whether only blanks come before `offset` on its line.
    pub fn starts_line(&self, offset: usize) -> bool {
        self.line_start(offset) + self.line_indent(offset).len() == offset
    }

    /// End of `node` with the comment that follows it on the same line. When
    /// more code follows, comments in between could belong to either: they are
    /// left out.
    pub fn tail(&self, node: &SyntaxNode) -> Tail {
        let node_end = usize::from(node.text_range().end());
        let mut end = node_end;
        let mut next = node.last_token().and_then(|t| t.next_token());
        while let Some(token) = next {
            match token.kind() {
                WHITESPACE if token.text().contains('\n') => break,
                WHITESPACE => {}
                LINE_COMMENT => {
                    // With CRLF line endings the token holds the `\r`.
                    let text = token.text();
                    let text = text.strip_suffix('\r').unwrap_or(text);
                    return Tail {
                        end: usize::from(token.text_range().start()) + text.len(),
                        ends_line: true,
                        line_comment: true,
                    };
                }
                BLOCK_COMMENT if !token.text().contains('\n') => {
                    end = token.text_range().end().into();
                }
                _ => {
                    return Tail {
                        end: node_end,
                        ends_line: false,
                        line_comment: false,
                    };
                }
            }
            next = token.next_token();
        }
        Tail {
            end,
            ends_line: true,
            line_comment: false,
        }
    }

    /// Start of the comments written on the lines right above `node`, which
    /// describe it, or of `node` itself. Customizer group headers are not
    /// descriptions.
    pub fn lead(&self, node: &SyntaxNode) -> usize {
        let mut start = usize::from(node.text_range().start());
        if !self.starts_line(start) {
            return start;
        }
        let mut previous = node.first_token().and_then(|t| t.prev_token());
        while let Some(token) = previous {
            let at = usize::from(token.text_range().start());
            match token.kind() {
                WHITESPACE if token.text().matches('\n').count() <= 1 => {}
                LINE_COMMENT if self.starts_line(at) => start = at,
                BLOCK_COMMENT
                    if self.starts_line(at)
                        && !token
                            .text()
                            .trim_start_matches("/*")
                            .trim_start()
                            .starts_with('[') =>
                {
                    start = at;
                }
                _ => break,
            }
            previous = token.prev_token();
        }
        start
    }

    /// Whether a comment begins in `range`. Its end does not count: with CRLF
    /// line endings a `//` comment also holds the `\r`, which is after the end
    /// given by [`Self::tail`].
    pub fn has_comment(&self, range: Range<usize>) -> bool {
        self.root
            .descendants_with_tokens()
            .filter_map(SyntaxElement::into_token)
            .any(|t| {
                matches!(t.kind(), LINE_COMMENT | BLOCK_COMMENT)
                    && range.contains(&usize::from(t.text_range().start()))
            })
    }

    /// Moves the lines of `range` after the first from the indentation
    /// `from` to `to`.
    pub fn reindent(&self, range: Range<usize>, from: &str, to: &str) -> Vec<TextEdit> {
        reindent(self.source, &self.root, range, from, to)
    }

    /// New code given by the caller, ready to be placed at an indentation. The
    /// first line has none.
    pub fn snippet(&self, code: &str, indent: &str) -> Result<String, EditError> {
        let code = code.trim();
        let parsed = parse(code);
        let root = parsed.syntax();
        if !parsed.errors().is_empty() || root.children().next().is_none() {
            return Err(EditError::InvalidSnippet {
                code: code.to_string(),
            });
        }
        let edits = reindent(code, &root, 0..code.len(), "", indent);
        let text = splice(code, 0..code.len(), &edits)?.replace("\r\n", "\n");
        Ok(if self.eol == "\n" {
            text
        } else {
            text.replace('\n', self.eol)
        })
    }
}

fn line_start(source: &str, offset: usize) -> usize {
    match source[..offset].rfind('\n') {
        Some(newline) => newline + 1,
        // The byte order mark is not part of the first line.
        None if source.starts_with('\u{feff}') => '\u{feff}'.len_utf8().min(offset),
        None => 0,
    }
}

fn line_indent(source: &str, offset: usize) -> &str {
    let line = &source[line_start(source, offset)..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// One level of indentation: that of the first block written on several
/// lines, or four spaces.
fn indent_unit(source: &str, root: &SyntaxNode) -> String {
    for block in root.descendants().filter(|n| n.kind() == BLOCK) {
        let Some(first) = block.children().next() else {
            continue;
        };
        let outer = usize::from(block.text_range().start());
        let inner = usize::from(first.text_range().start());
        let inner_indent = line_indent(source, inner);
        if line_start(source, outer) == line_start(source, inner)
            || line_start(source, inner) + inner_indent.len() != inner
        {
            continue;
        }
        if let Some(unit) = inner_indent.strip_prefix(line_indent(source, outer))
            && !unit.is_empty()
        {
            return unit.to_string();
        }
    }
    "    ".to_string()
}

fn reindent(
    source: &str,
    root: &SyntaxNode,
    range: Range<usize>,
    from: &str,
    to: &str,
) -> Vec<TextEdit> {
    if from == to {
        return Vec::new();
    }
    // Lines that begin inside a string are part of its value.
    let strings: Vec<Range<usize>> = root
        .descendants_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .filter(|t| t.kind() == STRING && t.text().contains('\n'))
        .map(|t| byte_range(t.text_range()))
        .collect();
    let mut edits = Vec::new();
    for (newline, _) in source[range.clone()].match_indices('\n') {
        let start = range.start + newline + 1;
        let line = source[start..range.end].split('\n').next().unwrap_or("");
        if line.trim_matches([' ', '\t', '\r']).is_empty()
            || strings.iter().any(|s| s.start < start && start < s.end)
        {
            continue;
        }
        if let Some(extra) = to.strip_prefix(from) {
            // Lines less indented than the statement move as well.
            let at = if line.starts_with(from) {
                start + from.len()
            } else {
                start
            };
            edits.push(TextEdit::insert(at, extra));
        } else if let Some(extra) = from.strip_prefix(to) {
            if line.starts_with(from) {
                edits.push(TextEdit::delete(start + to.len()..start + from.len()));
            } else if line.starts_with(extra) {
                edits.push(TextEdit::delete(start..start + extra.len()));
            }
        } else if line.starts_with(from) {
            edits.push(TextEdit::new(start..start + from.len(), to));
        }
    }
    edits
}

// ------------------------------------------------------------------ tree

pub(super) fn is_instantiation(node: &SyntaxNode) -> bool {
    matches!(node.kind(), MODULE_CALL | IF_STMT)
}

/// Tokens directly under `node`, without blanks and comments.
pub(super) fn own_tokens(node: &SyntaxNode) -> impl Iterator<Item = SyntaxToken> + use<> {
    node.children_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .filter(|t| !t.kind().is_trivia())
}

/// Name of the module a statement instantiates; `None` for `if`.
pub(super) fn call_name(node: &SyntaxNode) -> Option<String> {
    if node.kind() != MODULE_CALL {
        return None;
    }
    own_tokens(node)
        .find(|t| matches!(t.kind(), IDENT | FOR_KW | LET_KW | ECHO_KW | ASSERT_KW))
        .map(|t| t.text().to_string())
}

/// Name given by an assignment, a parameter or a definition.
pub(super) fn declared_name(node: &SyntaxNode) -> Option<String> {
    own_tokens(node)
        .find(|t| t.kind() == IDENT)
        .map(|t| t.text().to_string())
}

/// Whether a block only groups statements of the scope around it.
pub(super) fn is_bare_block(node: &SyntaxNode) -> bool {
    node.kind() == BLOCK
        && node
            .parent()
            .is_some_and(|p| matches!(p.kind(), SOURCE_FILE | BLOCK))
}

/// Statements of a scope, those in bare blocks included.
pub(super) fn scope_statements(scope: &SyntaxNode) -> Vec<SyntaxNode> {
    let mut out = Vec::new();
    for child in scope.children() {
        if child.kind() == BLOCK {
            out.extend(scope_statements(&child));
        } else {
            out.push(child);
        }
    }
    out
}

/// The definition of a module written in this file. With several of the same
/// name the last one counts, like in OpenSCAD.
pub(super) fn module_definition(root: &SyntaxNode, name: &str) -> Option<SyntaxNode> {
    root.descendants()
        .filter(|n| n.kind() == MODULE_DEF && declared_name(n).as_deref() == Some(name))
        .last()
}
