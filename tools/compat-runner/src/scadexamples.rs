//! `--scadexamples <LIBRARY>`: extracts `// Example` and `// Examples`
//! documentation blocks from a library's `.scad` files (such as BOSL2) into
//! `<workspace>/target/scadexamples/<library>/cases`, records OpenSCAD's
//! geometry/logs with `--update-expected`, and compares `scadr` against them.
//!
//! 2D examples (`2D`, `2DMed`, `Big2D`, ...) are wrapped identically on both
//! sides in `module __scadexample_2d__() { ... } linear_extrude(height = 1) __scadexample_2d__();`
//! so they can be exported to ASCII STL and compared as 3D geometry.
//!
//! Skipped examples (`NORENDER`, `Anim`, `$t`, or rendering nothing in
//! OpenSCAD) and message-only differences are tracked separately from geometry
//! failures.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::geometry::{self, GeoOutcome, Record, Verdict};
use crate::json;
use crate::{Case, Options, diff};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    NoRender,
    Anim,
    DollarT,
}

#[derive(Debug, Clone)]
pub struct ExampleMeta {
    pub name: String,
    pub source_file: String,
    pub is_2d: bool,
    pub skip: Option<SkipReason>,
    pub path: PathBuf,
}

pub struct ExtractResult {
    pub entries: Vec<ExampleMeta>,
    pub total_blocks: usize,
}

/// Extracts all `// Example` / `// Examples` blocks from `library/*.scad`
/// into `cases_dir`, replacing any existing `.scad` files there.
pub fn extract(library: &Path, cases_dir: &Path) -> Result<ExtractResult, String> {
    let library = std::path::absolute(library)
        .map_err(|e| format!("invalid library path {}: {e}", library.display()))?;
    let ignored = read_ignored_files(&library);

    let mut files: Vec<PathBuf> = std::fs::read_dir(&library)
        .map_err(|e| format!("cannot read {}: {e}", library.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension().and_then(|e| e.to_str()) == Some("scad")
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| !is_ignored(n, &ignored))
        })
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(format!("no .scad files in {}", library.display()));
    }

    std::fs::create_dir_all(cases_dir)
        .map_err(|e| format!("cannot create {}: {e}", cases_dir.display()))?;
    for entry in std::fs::read_dir(cases_dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("scad") {
            let _ = std::fs::remove_file(path);
        }
    }

    let mut used_names = HashSet::new();
    let mut entries = Vec::new();
    let mut total_blocks = 0;

    for file in files {
        let text = std::fs::read_to_string(&file)
            .map_err(|e| format!("cannot read {}: {e}", file.display()))?;
        let file_name = file
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown.scad")
            .to_string();
        let stem = file
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown");

        let parsed = parse_file_examples(&text);
        total_blocks += parsed.blocks;

        let mut header = String::new();
        if !parsed.includes.is_empty() {
            header.push_str(&parsed.includes.join("\n"));
            header.push('\n');
        }
        if !parsed.common_code.is_empty() {
            header.push_str(&parsed.common_code.join("\n"));
            header.push('\n');
        }

        for (idx, ex) in parsed.examples.into_iter().enumerate() {
            let slug = slugify(&ex.title);
            let base = if slug.is_empty() {
                format!("{stem}__{:03}", idx + 1)
            } else {
                format!("{stem}__{:03}_{slug}", idx + 1)
            };
            let mut name = base.clone();
            let mut n = 2;
            while !used_names.insert(name.clone()) {
                name = format!("{base}_{n}");
                n += 1;
            }
            let case_path = cases_dir.join(format!("{name}.scad"));
            if ex.skip.is_none() {
                let mut script = header.clone();
                if ex.is_2d {
                    script.push_str("module __scadexample_2d__() {\n");
                    script.push_str(&ex.code);
                    if !ex.code.ends_with('\n') {
                        script.push('\n');
                    }
                    script.push_str("}\nlinear_extrude(height = 1) __scadexample_2d__();\n");
                } else {
                    script.push_str(&ex.code);
                    if !ex.code.ends_with('\n') {
                        script.push('\n');
                    }
                }
                std::fs::write(&case_path, script)
                    .map_err(|e| format!("cannot write {}: {e}", case_path.display()))?;
            }
            entries.push(ExampleMeta {
                name,
                source_file: file_name.clone(),
                is_2d: ex.is_2d,
                skip: ex.skip,
                path: case_path,
            });
        }
    }

    Ok(ExtractResult {
        entries,
        total_blocks,
    })
}

fn read_ignored_files(library: &Path) -> Vec<String> {
    let rc_path = library.join(".openscad_docsgen_rc");
    let Ok(text) = std::fs::read_to_string(rc_path) else {
        return Vec::new();
    };
    let mut ignored = Vec::new();
    let mut in_ignore = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed == "IgnoreFiles:" {
            in_ignore = true;
            continue;
        }
        if in_ignore {
            if line.starts_with(' ') || line.starts_with('\t') {
                if !trimmed.is_empty() {
                    ignored.push(trimmed.to_string());
                }
            } else if !trimmed.is_empty() {
                in_ignore = false;
            }
        }
    }
    ignored
}

fn is_ignored(filename: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|pat| {
        if let Some((prefix, suffix)) = pat.split_once('*') {
            filename.starts_with(prefix)
                && filename.ends_with(suffix)
                && filename.len() >= prefix.len() + suffix.len()
        } else {
            filename == pat
        }
    })
}

struct ParsedExample {
    title: String,
    is_2d: bool,
    skip: Option<SkipReason>,
    code: String,
}

struct FileExamples {
    includes: Vec<String>,
    common_code: Vec<String>,
    examples: Vec<ParsedExample>,
    blocks: usize,
}

fn parse_file_examples(text: &str) -> FileExamples {
    let lines: Vec<&str> = text.lines().collect();
    let mut includes = Vec::new();
    let mut common_code = Vec::new();
    let mut examples = Vec::new();
    let mut blocks = 0;

    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim_end();
        if line.starts_with("// Includes:") {
            let (body, next) = read_block_body(&lines, i + 1);
            includes.extend(body);
            i = next;
            continue;
        }
        if line.starts_with("// CommonCode:") {
            let (body, next) = read_block_body(&lines, i + 1);
            common_code.extend(body);
            i = next;
            continue;
        }
        if let Some((plural, tags, title)) = parse_example_header(line) {
            blocks += 1;
            let (body, next) = read_block_body(&lines, i + 1);
            let is_2d = tags.iter().any(|t| t.contains("2D"));
            let tag_skip = if tags.iter().any(|t| t == "NORENDER") {
                Some(SkipReason::NoRender)
            } else if tags.iter().any(|t| t == "Anim") {
                Some(SkipReason::Anim)
            } else {
                None
            };
            if plural {
                for code_line in body {
                    if code_line.trim().is_empty() {
                        continue;
                    }
                    let skip = tag_skip.or_else(|| {
                        if uses_dollar_t(&code_line) {
                            Some(SkipReason::DollarT)
                        } else {
                            None
                        }
                    });
                    examples.push(ParsedExample {
                        title: title.clone(),
                        is_2d,
                        skip,
                        code: code_line,
                    });
                }
            } else {
                let code = body.join("\n");
                let skip = tag_skip.or_else(|| {
                    if uses_dollar_t(&code) {
                        Some(SkipReason::DollarT)
                    } else {
                        None
                    }
                });
                examples.push(ParsedExample {
                    title,
                    is_2d,
                    skip,
                    code,
                });
            }
            i = next;
            continue;
        }
        i += 1;
    }

    FileExamples {
        includes,
        common_code,
        examples,
        blocks,
    }
}

/// Parses `// Example:` / `// Example(...): Title` / `// Examples(...): Title`.
/// Also tolerates BOSL2's occasional missing `)` before `:` (e.g.
/// `// Example(2D,Med,NoAxes: Title`).
fn parse_example_header(line: &str) -> Option<(bool, Vec<String>, String)> {
    let rest = line.strip_prefix("// ")?;
    let (plural, after_kw) = if let Some(r) = rest.strip_prefix("Examples") {
        (true, r)
    } else {
        let r = rest.strip_prefix("Example")?;
        (false, r)
    };
    if let Some(title) = after_kw.strip_prefix(':') {
        return Some((plural, Vec::new(), title.trim().to_string()));
    }
    let after_paren = after_kw.strip_prefix('(')?;
    // Find `):` or a bare `:` if `)` was omitted before `:`.
    let (raw_tags, title) = {
        let colon = after_paren.find(':')?;
        let before_colon = &after_paren[..colon];
        let raw_tags = before_colon.strip_suffix(')').unwrap_or(before_colon);
        (raw_tags, after_paren[colon + 1..].trim())
    };
    let tags = split_tags(raw_tags);
    Some((plural, tags, title.to_string()))
}

/// Splits metadata tags on `,` or `;`, ignoring separators inside `[...]`.
fn split_tags(raw: &str) -> Vec<String> {
    let mut tags = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (idx, ch) in raw.char_indices() {
        match ch {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            ',' | ';' if depth == 0 => {
                let tok = raw[start..idx].trim();
                if !tok.is_empty() {
                    tags.push(tok.to_string());
                }
                start = idx + ch.len_utf8();
            }
            _ => {}
        }
    }
    let tail = raw[start..].trim();
    if !tail.is_empty() {
        tags.push(tail.to_string());
    }
    tags
}

/// Reads consecutive indented comment body lines (`//  ...` or `//   ...`).
/// Strips up to 3 leading spaces after `//` and any `--` docsgen hidden-line
/// prefix.
fn read_block_body(lines: &[&str], mut i: usize) -> (Vec<String>, usize) {
    let mut out = Vec::new();
    while i < lines.len() {
        let raw = lines[i].trim_end();
        let Some(after_slashes) = raw.strip_prefix("//") else {
            break;
        };
        if !after_slashes.starts_with("  ") {
            break;
        }
        let body = if let Some(s) = after_slashes.strip_prefix("   ") {
            s
        } else {
            after_slashes.strip_prefix("  ").unwrap_or(after_slashes)
        };
        let body = body.strip_prefix("--").unwrap_or(body);
        out.push(body.to_string());
        i += 1;
    }
    (out, i)
}

/// Checks whether OpenSCAD code references the `$t` animation variable
/// outside string literals and comments.
fn uses_dollar_t(code: &str) -> bool {
    let bytes = code.as_bytes();
    let mut i = 0;
    let mut in_str = false;
    let mut in_block_comment = false;
    while i < bytes.len() {
        if in_block_comment {
            if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                in_block_comment = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if in_str {
            if bytes[i] == b'\\' {
                i += 2;
            } else if bytes[i] == b'"' {
                in_str = false;
                i += 1;
            } else {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            in_block_comment = true;
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            in_str = true;
            i += 1;
            continue;
        }
        if bytes[i] == b'$' && bytes.get(i + 1) == Some(&b't') {
            let prev_ident = i > 0 && is_ident_char(bytes[i - 1]);
            let next_ident = bytes.get(i + 2).is_some_and(|&b| is_ident_char(b));
            if !prev_ident && !next_ident {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn slugify(title: &str) -> String {
    let mut slug = String::new();
    let mut prev_us = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_us = false;
        } else if !prev_us && !slug.is_empty() {
            slug.push('_');
            prev_us = true;
        }
        if slug.len() >= 40 {
            break;
        }
    }
    while slug.ends_with('_') {
        slug.pop();
    }
    slug
}

pub struct ExampleOutcome {
    pub meta: ExampleMeta,
    pub verdict: Verdict,
    /// True when geometry was empty in OpenSCAD (`expected.geometry.is_none()`).
    pub skipped_empty_openscad: bool,
    /// True when normalized stderr differs from OpenSCAD.
    pub log_differs: bool,
    /// First differing metric or failure category for grouping.
    pub failure_bucket: Option<String>,
    pub detail: String,
    pub report: String,
    pub elapsed: Duration,
}

pub fn check_case(o: &Options, meta: &ExampleMeta) -> ExampleOutcome {
    let mut out = ExampleOutcome {
        meta: meta.clone(),
        verdict: Verdict::Exact,
        skipped_empty_openscad: false,
        log_differs: false,
        failure_bucket: None,
        detail: String::new(),
        report: String::new(),
        elapsed: Duration::ZERO,
    };
    let exp_path = o.expected_dir.join(format!("{}.json", meta.name));
    let expected = match std::fs::read_to_string(&exp_path) {
        Err(_) => {
            out.verdict = Verdict::Skip;
            out.detail = "no expected .json (run --scadexamples ... --update-expected)".into();
            return out;
        }
        Ok(text) => match json::parse(&text).and_then(|j| Record::from_json(&j)) {
            Ok(r) => r,
            Err(e) => {
                out.verdict = Verdict::Error;
                out.failure_bucket = Some("bad_expected_json".into());
                out.detail = format!("{}: {e}", exp_path.display());
                return out;
            }
        },
    };

    if expected.geometry.is_none() {
        out.verdict = Verdict::Skip;
        out.skipped_empty_openscad = true;
        out.detail = expected
            .top_level
            .unwrap_or_else(|| "renders nothing in OpenSCAD".into());
        return out;
    }

    let case = Case {
        name: meta.name.clone(),
        path: meta.path.clone(),
        extra_args: Vec::new(),
    };
    let dir = o.out_dir.join("scadexamples").join("engine");
    let mut geo = GeoOutcome::new(&meta.name);
    let Some(actual) = geometry::record_case(&o.engine, o, &case, &dir, &mut geo) else {
        out.verdict = geo.verdict;
        out.detail = geo.detail;
        out.elapsed = geo.elapsed;
        out.failure_bucket = Some(match geo.verdict {
            Verdict::Timeout => "timeout".into(),
            _ => "error".into(),
        });
        return out;
    };
    out.elapsed = geo.elapsed;
    let _ = std::fs::write(
        dir.join(format!("{}.json", meta.name)),
        actual.to_json().to_pretty(),
    );

    let log_differs = !o.ignore_log && expected.log != actual.log;
    let mut geo_o = o.clone_for_geo_only();
    geo_o.ignore_log = true;
    let first_metric = geometry::compare_with_bucket(&geo_o, &expected, &actual, &mut geo);
    if log_differs {
        geo.report.push_str(&diff::unified_diff(
            &expected.log,
            &actual.log,
            &format!("expected/{}.json log", meta.name),
            "actual log",
        ));
    }

    out.verdict = geo.verdict;
    out.log_differs = log_differs;
    out.failure_bucket = if geo.verdict == Verdict::Fail {
        first_metric
    } else {
        None
    };
    out.detail = geo.detail;
    out.report = geo.report;
    out
}

pub fn update_case(o: &Options, meta: &ExampleMeta) -> GeoOutcome {
    let case = Case {
        name: meta.name.clone(),
        path: meta.path.clone(),
        extra_args: Vec::new(),
    };
    geometry::update_case_in(o, &case, "scadexamples")
}

pub fn print_report(
    o: &Options,
    extracted: &[ExampleMeta],
    results: &[ExampleOutcome],
    wall_elapsed: Duration,
) -> bool {
    let skipped_norender = extracted
        .iter()
        .filter(|e| e.skip == Some(SkipReason::NoRender))
        .count();
    let skipped_anim = extracted
        .iter()
        .filter(|e| e.skip == Some(SkipReason::Anim))
        .count();
    let skipped_dollar_t = extracted
        .iter()
        .filter(|e| e.skip == Some(SkipReason::DollarT))
        .count();
    let skipped_empty = results.iter().filter(|r| r.skipped_empty_openscad).count();
    let skipped_missing = results
        .iter()
        .filter(|r| r.verdict == Verdict::Skip && !r.skipped_empty_openscad)
        .count();

    let mut bad_lines = Vec::new();
    for r in results {
        let is_msg_only = r.verdict != Verdict::Fail
            && r.verdict != Verdict::Error
            && r.verdict != Verdict::Timeout
            && r.log_differs;
        if matches!(r.verdict, Verdict::Fail | Verdict::Error | Verdict::Timeout) || is_msg_only {
            bad_lines.push((r, is_msg_only));
        }
    }

    if !bad_lines.is_empty() {
        let width = bad_lines
            .iter()
            .map(|(r, _)| r.meta.name.len())
            .max()
            .unwrap_or(4)
            .max(4);
        println!(
            "{:<width$}  {:<10}  {:>7}  DETAIL",
            "CASE", "RESULT", "TIME"
        );
        for (r, is_msg_only) in &bad_lines {
            let label = if *is_msg_only {
                "MSG_DIFF"
            } else {
                r.verdict.label()
            };
            let dim = if r.meta.is_2d { "2D" } else { "3D" };
            let detail = if *is_msg_only {
                format!("[{dim}] log differs ({})", r.verdict.label())
            } else if r.log_differs {
                format!("[{dim}] {}; log differs", r.detail)
            } else {
                format!("[{dim}] {}", r.detail)
            };
            println!(
                "{:<width$}  {:<10}  {:>6.2}s  {}",
                r.meta.name,
                label,
                r.elapsed.as_secs_f64(),
                detail
            );
        }
    }

    if o.verbose {
        for (r, _) in &bad_lines {
            if !r.report.is_empty() {
                println!("\n=== {} ({}) ===", r.meta.name, r.verdict.label());
                print!("{}", r.report);
            }
        }
    }

    println!();
    println!(
        "Extracted {} examples ({} skipped at extract: {} NORENDER, {} Anim, {} uses $t)",
        extracted.len(),
        skipped_norender + skipped_anim + skipped_dollar_t,
        skipped_norender,
        skipped_anim,
        skipped_dollar_t
    );
    println!(
        "Skipped at run: {} rendered nothing in OpenSCAD, {} missing expected .json",
        skipped_empty, skipped_missing
    );

    let print_dim_summary = |label: &str, want_2d: Option<bool>| {
        let subset: Vec<&ExampleOutcome> = results
            .iter()
            .filter(|r| r.verdict != Verdict::Skip && want_2d.is_none_or(|d| r.meta.is_2d == d))
            .collect();
        let total = subset.len();
        let exact = subset
            .iter()
            .filter(|r| r.verdict == Verdict::Exact)
            .count();
        let equiv = subset
            .iter()
            .filter(|r| r.verdict == Verdict::Equivalent)
            .count();
        let msg_only = subset
            .iter()
            .filter(|r| matches!(r.verdict, Verdict::Exact | Verdict::Equivalent) && r.log_differs)
            .count();
        let fail = subset.iter().filter(|r| r.verdict == Verdict::Fail).count();
        let err = subset
            .iter()
            .filter(|r| r.verdict == Verdict::Error)
            .count();
        let to = subset
            .iter()
            .filter(|r| r.verdict == Verdict::Timeout)
            .count();
        let pct = |n: usize| {
            if total == 0 {
                0.0
            } else {
                100.0 * n as f64 / total as f64
            }
        };
        println!(
            "{label:<10}: {total} evaluated, {exact} exact, {equiv} equivalent ({:.1}% exact, {:.1}% exact+equiv), {msg_only} msg-only diffs, {fail} failed, {err} errors, {to} timeouts",
            pct(exact),
            pct(exact + equiv)
        );
    };
    print_dim_summary("3D", Some(false));
    print_dim_summary("2D (extr)", Some(true));
    print_dim_summary("Combined", None);

    let mut by_metric: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_file: BTreeMap<String, usize> = BTreeMap::new();
    let mut msg_by_file: BTreeMap<String, usize> = BTreeMap::new();
    for r in results {
        if let Some(bucket) = &r.failure_bucket {
            *by_metric.entry(bucket.clone()).or_insert(0) += 1;
            *by_file.entry(r.meta.source_file.clone()).or_insert(0) += 1;
        } else if r.log_differs && r.verdict != Verdict::Skip {
            *msg_by_file.entry(r.meta.source_file.clone()).or_insert(0) += 1;
        }
    }

    if !by_metric.is_empty() {
        let mut items: Vec<_> = by_metric.into_iter().collect();
        items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        println!("\nGeometry failures by first differing metric:");
        for (metric, count) in items {
            println!("  {count:>4}  {metric}");
        }
    }
    if !by_file.is_empty() {
        let mut items: Vec<_> = by_file.into_iter().collect();
        items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        println!("\nGeometry failures by file:");
        for (file, count) in items {
            println!("  {count:>4}  {file}");
        }
    }
    if !msg_by_file.is_empty() {
        let mut items: Vec<_> = msg_by_file.into_iter().collect();
        items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        println!("\nMessage-only differences by file:");
        for (file, count) in items {
            println!("  {count:>4}  {file}");
        }
    }

    let cpu_total: Duration = results.iter().map(|r| r.elapsed).sum();
    let evaluated = results
        .iter()
        .filter(|r| r.verdict != Verdict::Skip)
        .count();
    let mean_ms = if evaluated == 0 {
        0.0
    } else {
        cpu_total.as_secs_f64() * 1000.0 / evaluated as f64
    };
    println!(
        "\nEngine timing: {:.2}s wall clock, {:.2}s cumulative CPU ({:.1} ms/case across {evaluated} cases)",
        wall_elapsed.as_secs_f64(),
        cpu_total.as_secs_f64(),
        mean_ms
    );

    let bad_geom = results
        .iter()
        .filter(|r| matches!(r.verdict, Verdict::Fail | Verdict::Error | Verdict::Timeout))
        .count();
    evaluated > 0 && bad_geom == 0 && skipped_missing == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headers_and_tags() {
        assert_eq!(
            parse_example_header("// Example: Simple title"),
            Some((false, vec![], "Simple title".into()))
        );
        assert_eq!(
            parse_example_header("// Examples(2DMed):"),
            Some((true, vec!["2DMed".into()], "".into()))
        );
        assert_eq!(
            parse_example_header("// Example(3D,NoAxes,VPR=[55,0,25],VPD=140): Desc"),
            Some((
                false,
                vec![
                    "3D".into(),
                    "NoAxes".into(),
                    "VPR=[55,0,25]".into(),
                    "VPD=140".into(),
                ],
                "Desc".into()
            ))
        );
        // Missing ')' typo seen in BOSL2 isosurface.scad
        assert_eq!(
            parse_example_header("// Example(2D,Med,NoAxes: Demo"),
            Some((
                false,
                vec!["2D".into(), "Med".into(), "NoAxes".into()],
                "Demo".into()
            ))
        );
    }

    #[test]
    fn detects_dollar_t_only_as_identifier() {
        assert!(uses_dollar_t("zrot($t*360) cube(10);"));
        assert!(uses_dollar_t("x = $t;"));
        assert!(!uses_dollar_t("cuboid(10, $tags=\"a\", $theta=30);"));
        assert!(!uses_dollar_t("// comment with $t\ncube(10);"));
        assert!(!uses_dollar_t("echo(\"$t\");"));
    }

    #[test]
    fn parses_file_examples_with_includes_and_common_code() {
        let src = "\
// Includes:
//   include <BOSL2/std.scad>
// CommonCode:
//   $fn = 32;
// Example(2D): Rect
//   --$fn = 16;
//   rect(10);
// Examples(NORENDER):
//   x = 1;
//   y = 2;
";
        let parsed = parse_file_examples(src);
        assert_eq!(parsed.includes, vec!["include <BOSL2/std.scad>"]);
        assert_eq!(parsed.common_code, vec!["$fn = 32;"]);
        assert_eq!(parsed.blocks, 2);
        assert_eq!(parsed.examples.len(), 3);
        assert!(parsed.examples[0].is_2d);
        assert_eq!(parsed.examples[0].code, "$fn = 16;\nrect(10);");
        assert_eq!(parsed.examples[1].skip, Some(SkipReason::NoRender));
        assert_eq!(parsed.examples[2].skip, Some(SkipReason::NoRender));
    }

    #[test]
    fn ignores_wildcard_and_exact_patterns() {
        let pats = vec!["affine.scad".into(), "tmp_*.scad".into()];
        assert!(is_ignored("affine.scad", &pats));
        assert!(is_ignored("tmp_foo.scad", &pats));
        assert!(!is_ignored("shapes3d.scad", &pats));
    }
}
