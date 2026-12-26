//! Click on the model → code: which source produced each triangle of the
//! displayed model, the current selection, and its panel.
//!
//! A picked triangle has a chain of sources, from the top-level statement
//! down to the primitive (e.g. `table();` › `leg(3);` › `translate(…)` ›
//! `cube(1);`). One link of the chain is selected (the primitive at
//! first); every triangle produced through that code is highlighted, so
//! picking a statement inside a module shows all of its instances.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use eframe::egui;
use geometry::Mesh;
use geometry::csg::SourceRef;
use geometry::glam::DMat4;
use geometry::instance::{Drawing, Instance, Occurrence};
use mesher::{RenderOutput, Shape};
use scad_eval::Evaluator;
use scad_syntax::TextRange;
use scad_syntax::edit::{TextEdit, map_range};

/// Longest code excerpt kept per source, in lines.
const MAX_SNIPPET_LINES: usize = 12;
/// Longest one-line summary shown in the chain, in characters.
const MAX_SUMMARY_CHARS: usize = 60;
/// Deepest indentation of the chain, in links.
const MAX_INDENT: usize = 6;

/// A source span resolved to something a person can read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceLocation {
    pub path: PathBuf,
    /// 1-based.
    pub line: u32,
    pub end_line: u32,
    /// The code of the span, at most [`MAX_SNIPPET_LINES`] lines.
    pub snippet: String,
}

impl SourceLocation {
    fn file_name(&self) -> String {
        self.path.file_name().map_or_else(
            || self.path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        )
    }

    /// `name.scad, line 12` or `name.scad, lines 12–15`.
    pub fn describe(&self) -> String {
        if self.end_line > self.line {
            format!(
                "{}, lines {}–{}",
                self.file_name(),
                self.line,
                self.end_line
            )
        } else {
            format!("{}, line {}", self.file_name(), self.line)
        }
    }

    /// First line of the code, shortened.
    pub fn summary(&self) -> String {
        let first = self.snippet.lines().next().unwrap_or("").trim();
        let multi_line = self.snippet.trim_end().contains('\n');
        let mut summary: String = first.chars().take(MAX_SUMMARY_CHARS).collect();
        if multi_line || summary.len() < first.len() {
            summary.push('…');
        }
        summary
    }
}

/// A statement in a file, whatever number the evaluator gave to the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub path: PathBuf,
    pub range: TextRange,
}

impl Place {
    /// Where the statement is after changes to the text of `edited`. `None` when it was replaced or removed.
    fn after(self, edited: &Path, edits: &[TextEdit]) -> Option<Self> {
        if self.path != edited {
            return Some(self);
        }
        let range = map_range(self.range, edits)?;
        Some(Self { range, ..self })
    }
}

/// Byte range of a source in its file.
pub fn text_range(source: SourceRef) -> TextRange {
    TextRange::new(source.start.into(), source.end.into())
}

/// Which code produced each triangle of the displayed model.
#[derive(Debug, Default)]
pub struct Provenance {
    /// Per triangle: index into `chains`, or `u32::MAX` when unknown.
    triangle_sources: Vec<u32>,
    /// Per triangle: the copy of the object it belongs to.
    triangle_instances: Vec<u32>,
    instances: Vec<Instance>,
    occurrences: Vec<Occurrence>,
    drawings: Vec<Drawing>,
    /// The model is a 2D drawing.
    flat: bool,
    /// Chain of sources of each entry, outermost first.
    chains: Vec<Vec<SourceRef>>,
    locations: HashMap<SourceRef, SourceLocation>,
}

impl Provenance {
    /// Takes the provenance out of a render (the app needs it nowhere
    /// else, but for the colors) and resolves every source while the evaluator, which owns the
    /// source texts, is still alive. `None` when nothing is traced (no
    /// geometry).
    pub fn take(output: &mut RenderOutput, evaluator: &Evaluator) -> Option<Self> {
        if output.triangle_sources.is_empty() {
            return None;
        }
        // The colors of the triangles are found from them afterwards.
        let triangle_sources = output.triangle_sources.clone();
        let triangle_instances = std::mem::take(&mut output.triangle_instances);
        let instances = std::mem::take(&mut output.instances);
        let occurrences = std::mem::take(&mut output.occurrences);
        let drawings = std::mem::take(&mut output.drawings);
        let flat = matches!(output.shape, Shape::Planar { .. });
        let chains = std::mem::take(&mut output.source_paths);
        let mut locations = HashMap::new();
        // The code of the 2D shapes inside extrusions is in no chain.
        let drawn = drawings
            .iter()
            .filter_map(|d| Some(occurrences.get(d.occurrence as usize)?.source));
        for source in chains.iter().flatten().copied().chain(drawn) {
            if locations.contains_key(&source) {
                continue;
            }
            if let Some(resolved) = evaluator.resolve_source(source) {
                let snippet = resolved
                    .snippet
                    .lines()
                    .take(MAX_SNIPPET_LINES)
                    .collect::<Vec<_>>()
                    .join("\n");
                let truncated = resolved.snippet.lines().count() > MAX_SNIPPET_LINES;
                locations.insert(
                    source,
                    SourceLocation {
                        path: resolved.path.to_path_buf(),
                        line: resolved.start_line_col.0,
                        end_line: resolved.end_line_col.0,
                        snippet: if truncated {
                            snippet + "\n…"
                        } else {
                            snippet
                        },
                    },
                );
            }
        }
        Some(Self {
            triangle_sources,
            triangle_instances,
            instances,
            occurrences,
            drawings,
            flat,
            chains,
            locations,
        })
    }

    /// Whether the model is a 2D drawing, not a solid.
    pub fn is_flat(&self) -> bool {
        self.flat
    }

    /// The 2D shapes evaluated, also those inside extrusions.
    pub fn drawings(&self) -> &[Drawing] {
        &self.drawings
    }

    /// The statements of the file at `path` that make the model, each one
    /// once, in the order they are written.
    pub fn top_statements(&self, path: &Path) -> Vec<SourceRef> {
        let mut found: Vec<SourceRef> = self
            .instances
            .iter()
            .filter_map(|i| self.chains.get(i.source as usize)?.first().copied())
            .filter(|source| self.is_in(*source, path))
            .collect();
        found.sort_by_key(|source| source.start);
        found.dedup();
        found
    }

    /// The statement at the top level of the program that the first object made
    /// by `range` of the file at `path` is part of.
    pub fn top_of(&self, path: &Path, range: TextRange) -> Option<SourceRef> {
        let place = Place {
            path: path.to_path_buf(),
            range,
        };
        self.chains[self.best_chain(&[], &place)?].first().copied()
    }

    /// A number per triangle of the model, equal for triangles of the same
    /// object: every iteration of a loop has its own.
    pub fn triangle_labels(&self) -> &[u32] {
        &self.triangle_instances
    }

    /// The selection for a picked triangle, with the primitive selected.
    pub fn select(&self, triangle: usize) -> Option<Selection> {
        let instance = *self.triangle_instances.get(triangle)?;
        let source = self.instances.get(instance as usize)?.source;
        let links = self.links(source as usize)?;
        Some(Selection {
            level: links.len() - 1,
            links,
            instance,
            chosen: false,
            triangles: 0,
        })
    }

    /// The links of a chain, never empty.
    fn links(&self, chain: usize) -> Option<Vec<Link>> {
        let links: Vec<Link> = self
            .chains
            .get(chain)?
            .iter()
            .filter_map(|s| {
                Some(Link {
                    source: *s,
                    location: self.locations.get(s)?.clone(),
                })
            })
            .collect();
        (!links.is_empty()).then_some(links)
    }

    /// The selection for a position in the code (the editor's cursor): the
    /// innermost traced code of `path` containing `offset`, so a cursor in
    /// `cube(1)` inside a module selects that cube in every instance of the
    /// module. `None` when no code that made geometry is there.
    pub fn select_at(&self, path: &Path, offset: usize) -> Option<Selection> {
        let contains = |s: &SourceRef| {
            (s.start as usize..=s.end as usize).contains(&offset)
                && self.locations.get(s).is_some_and(|l| l.path == path)
        };
        // Smallest span; among equal spans (`translate(…) cube(1);` and a
        // call made only of it) the deepest link.
        let (chain, depth) = self
            .chains
            .iter()
            .enumerate()
            .flat_map(|(index, chain)| {
                chain
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| contains(s))
                    .map(move |(depth, s)| (index, depth, s.len()))
            })
            .min_by_key(|&(_, depth, len)| (len, std::cmp::Reverse(depth)))
            .map(|(index, depth, _)| (index, depth))?;
        let target = self.chains[chain][depth];
        let links = self.links(chain)?;
        let level = links.iter().position(|l| l.source == target)?;
        Some(Selection {
            links,
            level,
            instance: self.nth_instance(chain, 0)?,
            chosen: true,
            triangles: 0,
        })
    }

    /// A selection of an older render in this one, following its code through
    /// the changes made to the text of `edited`. With `statement`, that
    /// statement of `edited` (already in the new text) is selected instead of
    /// the one that was. `None` when the code is gone or makes nothing.
    pub fn carry_over(
        &self,
        old: &Selection,
        older: &Self,
        edited: &Path,
        edits: &[TextEdit],
        statement: Option<TextRange>,
    ) -> Option<Selection> {
        let wanted: Vec<Option<Place>> = old
            .links
            .iter()
            .map(|link| link.place().after(edited, edits))
            .collect();
        let current = match statement {
            Some(range) => Place {
                path: edited.to_path_buf(),
                range,
            },
            None => wanted[old.level.min(wanted.len() - 1)].clone()?,
        };
        let chain = self.best_chain(&wanted, &current)?;
        let links = self.links(chain)?;
        let level = links.iter().position(|l| l.place() == current)?;
        let copy = older.copy_number(old.instance).unwrap_or(0);
        Some(Selection {
            links,
            level,
            instance: self.nth_instance(chain, copy)?,
            chosen: old.chosen,
            triangles: 0,
        })
    }

    /// The selection of a statement of `path`: the first object it made.
    pub fn select_statement(&self, path: &Path, range: TextRange) -> Option<Selection> {
        self.select_through(path, &[], range)
    }

    /// Like [`Self::select_statement`], for a statement reached through these
    /// others (calls of modules) of the same file.
    pub fn select_through(
        &self,
        path: &Path,
        through: &[TextRange],
        range: TextRange,
    ) -> Option<Selection> {
        let at = |range: TextRange| Place {
            path: path.to_path_buf(),
            range,
        };
        let place = at(range);
        let wanted: Vec<Option<Place>> = through.iter().map(|r| Some(at(*r))).collect();
        let chain = self.best_chain(&wanted, &place)?;
        let links = self.links(chain)?;
        Some(Selection {
            level: links.iter().position(|l| l.place() == place)?,
            links,
            instance: self.nth_instance(chain, 0)?,
            chosen: true,
            triangles: 0,
        })
    }

    /// The object of this render that continues an object of an older one, and
    /// how it moved: from the old coordinates to the new ones.
    pub fn continuation(
        &self,
        older: &Self,
        instance: u32,
        edited: &Path,
        edits: &[TextEdit],
    ) -> Option<(u32, DMat4)> {
        let old = older.instances.get(instance as usize)?;
        let wanted: Vec<Option<Place>> = older
            .links(old.source as usize)?
            .iter()
            .map(|link| link.place().after(edited, edits))
            .collect();
        let shape = wanted.last()?.clone()?;
        let chain = self.best_chain(&wanted, &shape)?;
        let new = self.nth_instance(chain, older.copy_number(instance)?)?;
        let placement = self.instances[new as usize].placement;
        let inverse = old.placement.try_inverse()?;
        Some((new, placement * inverse))
    }

    /// The chain through `current` with the most statements in common with
    /// `wanted`; the shortest, then the first, among equals.
    fn best_chain(&self, wanted: &[Option<Place>], current: &Place) -> Option<usize> {
        use std::cmp::Reverse;
        let is_at = |source: &SourceRef, place: &Place| {
            text_range(*source) == place.range
                && self
                    .locations
                    .get(source)
                    .is_some_and(|l| l.path == place.path)
        };
        self.chains
            .iter()
            .enumerate()
            .filter(|(_, chain)| chain.iter().any(|s| is_at(s, current)))
            .max_by_key(|(index, chain)| {
                let common = wanted
                    .iter()
                    .flatten()
                    .filter(|place| chain.iter().any(|s| is_at(s, place)))
                    .count();
                (common, Reverse(chain.len()), Reverse(*index))
            })
            .map(|(index, _)| index)
    }

    /// How many objects made by the same chain come before this one.
    fn copy_number(&self, instance: u32) -> Option<usize> {
        let source = self.instances.get(instance as usize)?.source;
        let before = &self.instances[..instance as usize];
        Some(before.iter().filter(|i| i.source == source).count())
    }

    /// The copy with this number of the object made by a chain, or the last.
    fn nth_instance(&self, chain: usize, copy: usize) -> Option<u32> {
        let mut found = None;
        let copies = self
            .instances
            .iter()
            .enumerate()
            .filter(|(_, i)| i.source as usize == chain);
        for (index, _) in copies.take(copy + 1) {
            found = Some(index as u32);
        }
        found
    }

    /// Whether an evaluation of a statement is under another, or is that one.
    pub fn is_under(&self, occurrence: u32, other: u32) -> bool {
        let mut index = Some(occurrence);
        while let Some(i) = index {
            // A statement is evaluated after those around it.
            if i <= other {
                return i == other;
            }
            index = self.occurrences.get(i as usize).and_then(|o| o.parent);
        }
        false
    }

    /// The statements of the file at `path` that were evaluated, also those
    /// that left nothing in the model. `None` when nothing in the model comes
    /// from that file.
    pub fn evaluated(&self, path: &Path) -> Option<HashSet<TextRange>> {
        let known = self.locations.iter().find(|(_, l)| l.path == path)?;
        let file = known.0.file;
        let sources = self.occurrences.iter().map(|o| o.source);
        let here = sources.filter(|source| source.file == file);
        Some(here.map(text_range).collect())
    }

    /// The code of something that was evaluated.
    pub fn location(&self, source: SourceRef) -> Option<&SourceLocation> {
        self.locations.get(&source)
    }

    /// Whether a source that made something is in the file at `path`.
    pub fn is_in(&self, source: SourceRef, path: &Path) -> bool {
        self.locations.get(&source).is_some_and(|l| l.path == path)
    }

    pub fn instances(&self) -> &[Instance] {
        &self.instances
    }

    pub fn occurrence(&self, index: u32) -> Option<&Occurrence> {
        self.occurrences.get(index as usize)
    }

    /// The nearest evaluation of the statement `source` around an occurrence,
    /// itself included.
    pub fn occurrence_around(&self, occurrence: u32, source: SourceRef) -> Option<u32> {
        let mut index = Some(occurrence);
        while let Some(i) = index {
            let occurrence = self.occurrences.get(i as usize)?;
            if occurrence.source == source {
                return Some(i);
            }
            index = occurrence.parent;
        }
        None
    }

    /// Which link a click selects while an object tool is in use: the whole
    /// object as the file at `path` has it at its top level, or, when that is
    /// already selected, the next part of it that is not all of it.
    pub fn object_level(
        &self,
        previous: Option<&Selection>,
        picked: &Selection,
        path: &Path,
    ) -> usize {
        let Some(previous) = previous.filter(|p| {
            let link = picked.links.get(p.level);
            link.is_some_and(|l| l.source == p.current().source)
        }) else {
            return 0;
        };
        let through = |source: SourceRef| -> Vec<bool> {
            self.chains.iter().map(|c| c.contains(&source)).collect()
        };
        let whole = through(previous.current().source);
        (previous.level + 1..picked.links.len())
            .find(|&i| {
                let link = &picked.links[i];
                link.location.path == path && through(link.source) != whole
            })
            .unwrap_or(0)
    }

    /// The triangles of `model` produced through any of `sources`.
    pub fn highlight(&self, model: &Mesh, sources: &[SourceRef]) -> Mesh {
        let through: Vec<bool> = self
            .chains
            .iter()
            .map(|chain| sources.iter().any(|source| chain.contains(source)))
            .collect();
        let triangles = model
            .triangles
            .iter()
            .zip(&self.triangle_sources)
            .filter(|&(_, &index)| through.get(index as usize).copied().unwrap_or(false))
            .map(|(tri, _)| *tri)
            .collect();
        Mesh {
            vertices: model.vertices.clone(),
            triangles,
        }
    }
}

/// One step of a chain of sources.
#[derive(Debug, Clone)]
pub struct Link {
    pub source: SourceRef,
    pub location: SourceLocation,
}

impl Link {
    pub fn place(&self) -> Place {
        Place {
            path: self.location.path.clone(),
            range: text_range(self.source),
        }
    }
}

/// The picked code.
#[derive(Debug, Clone)]
pub struct Selection {
    /// From the top-level statement down to the primitive.
    pub links: Vec<Link>,
    /// The selected link; its code is highlighted.
    pub level: usize,
    /// The copy of the object that was clicked.
    pub instance: u32,
    /// The link was chosen by the user (in the panel or with the cursor in
    /// the code), not by a click on the model.
    pub chosen: bool,
    /// Number of highlighted triangles, for the panel.
    pub triangles: usize,
}

impl Selection {
    pub fn current(&self) -> &Link {
        &self.links[self.level.min(self.links.len() - 1)]
    }

    /// The outermost link where two selections part: there each one is an
    /// object of its own next to the other. `None` when they are the same code.
    pub fn parting(&self, other: &Self) -> Option<usize> {
        self.links
            .iter()
            .zip(&other.links)
            .position(|(a, b)| a.source != b.source)
    }
}

/// What the user did in the selection panel.
pub enum SelectionEvent {
    None,
    /// Another link of the chain was chosen.
    Level(usize),
    Clear,
}

/// The "Selection" section of the model panel.
pub fn selection_ui(ui: &mut egui::Ui, selection: Option<&Selection>) -> SelectionEvent {
    let mut event = SelectionEvent::None;
    ui.horizontal(|ui| {
        crate::look::title(ui, crate::icons::Icon::SelectObject, "Selection");
        if selection.is_some() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button("Clear")
                    .on_hover_text("Clear the selection (Esc)")
                    .clicked()
                {
                    event = SelectionEvent::Clear;
                }
            });
        }
    });
    let Some(selection) = selection else {
        ui.weak("Click the model to find the code that made it.");
        return event;
    };

    ui.add_space(2.0);
    for (i, link) in selection.links.iter().enumerate() {
        ui.horizontal(|ui| {
            // Deep chains (libraries) stop indenting, to keep room for code.
            ui.add_space(8.0 * i.min(MAX_INDENT) as f32);
            let text = egui::RichText::new(format!(
                "{:>4}  {}",
                link.location.line,
                link.location.summary()
            ))
            .monospace();
            // Truncated, so long code does not widen the panel.
            if ui
                .add(egui::Button::selectable(i == selection.level, text).truncate())
                .on_hover_text(format!(
                    "{}\n{}",
                    link.location.describe(),
                    link.location.snippet
                ))
                .clicked()
                && i != selection.level
            {
                event = SelectionEvent::Level(i);
            }
        });
    }

    let current = selection.current();
    ui.add_space(6.0);
    ui.label(current.location.describe());
    ui.weak(format!(
        "{} highlighted triangle{}",
        selection.triangles,
        if selection.triangles == 1 { "" } else { "s" }
    ));
    ui.add_space(4.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(egui::Label::new(egui::RichText::new(&current.location.snippet).monospace()).wrap());
    });
    event
}

#[cfg(test)]
mod tests {
    use super::*;
    use geometry::glam::DVec3;
    use mesher::{RenderOptions, Shape};
    use scad_eval::EvalOptions;
    use scad_syntax::edit::text_change;

    fn render(code: &str) -> (Mesh, Provenance) {
        let mut evaluator = Evaluator::new(EvalOptions::default());
        let (nodes, error) = evaluator.run(Path::new("model.scad"), code);
        assert!(error.is_none());
        let mut output = mesher::render(&nodes, &RenderOptions::default()).expect("render");
        let provenance = Provenance::take(&mut output, &evaluator).expect("provenance");
        match output.shape {
            Shape::Solid(mesh) => (mesh, provenance),
            other => panic!("not a solid: {other:?}"),
        }
    }

    const TABLE: &str = "module leg(x) translate([x, 0, 0]) cube(1);\n\
                         module table() {\n  leg(0);\n  leg(3);\n}\n\
                         table();\n\
                         translate([0, 5, 0])\n  sphere(1, $fn = 8);\n";

    /// A triangle of the leg at x = 3.
    fn second_leg(mesh: &Mesh) -> usize {
        (0..mesh.triangle_count())
            .find(|&i| mesh.triangle(i).iter().all(|p| p.x >= 3.0 && p.y < 2.0))
            .expect("leg triangle")
    }

    #[test]
    fn the_colors_are_still_known_after_taking_the_provenance() {
        let mut evaluator = Evaluator::new(EvalOptions::default());
        let (nodes, _) = evaluator.run(Path::new("model.scad"), "color(\"red\") cube(1);");
        let mut output = mesher::render(&nodes, &RenderOptions::default()).expect("render");
        assert!(Provenance::take(&mut output, &evaluator).is_some());
        assert_eq!(output.triangle_colors(), [Some([1.0, 0.0, 0.0, 1.0]); 12]);
    }

    #[test]
    fn picking_resolves_the_chain_of_calls() {
        let (mesh, provenance) = render(TABLE);
        let selection = provenance.select(second_leg(&mesh)).expect("selection");
        let summaries: Vec<(u32, String)> = selection
            .links
            .iter()
            .map(|l| (l.location.line, l.location.summary()))
            .collect();
        assert_eq!(
            summaries,
            [
                (6, "table();".to_string()),
                (4, "leg(3);".to_string()),
                (1, "translate([x, 0, 0]) cube(1);".to_string()),
                (1, "cube(1);".to_string()),
            ]
        );
        assert_eq!(selection.level, 3);
        assert_eq!(
            selection.current().location.describe(),
            "model.scad, line 1"
        );
        // A statement spanning lines is summarized by its first one.
        let sphere = (0..mesh.triangle_count())
            .find(|&i| mesh.triangle(i)[0].y > 3.0)
            .expect("sphere triangle");
        let selection = provenance.select(sphere).expect("selection");
        let outer = &selection.links[0].location;
        assert_eq!(outer.summary(), "translate([0, 5, 0])…");
        assert_eq!(outer.describe(), "model.scad, lines 7–8");
    }

    #[test]
    fn highlight_follows_the_selected_link() {
        let (mesh, provenance) = render(TABLE);
        let selection = provenance.select(second_leg(&mesh)).expect("selection");
        let count = |level: usize| {
            provenance
                .highlight(&mesh, &[selection.links[level].source])
                .triangle_count()
        };
        // `cube(1)` and the `translate` in `leg`: both legs.
        assert_eq!(count(3), 24);
        assert_eq!(count(2), 24);
        // `leg(3);`: this leg only.
        assert_eq!(count(1), 12);
        // `table();`: the whole table, not the sphere.
        assert_eq!(count(0), 24);
        assert!(count(0) < mesh.triangle_count());
    }

    #[test]
    fn cursor_selects_the_innermost_code_under_it() {
        let (mesh, provenance) = render(TABLE);
        let file = Path::new("model.scad");
        let at = |needle: &str| TABLE.find(needle).expect("needle") + 1;
        let selected = |offset: usize| {
            provenance.select_at(file, offset).map(|s| {
                let link = s.current();
                (
                    link.location.summary(),
                    provenance.highlight(&mesh, &[link.source]).triangle_count(),
                )
            })
        };
        // The cube inside the module: every leg.
        assert_eq!(selected(at("cube(1)")), Some(("cube(1);".into(), 24)));
        // The call of one leg: that leg only.
        assert_eq!(selected(at("leg(3)")), Some(("leg(3);".into(), 12)));
        // Right after the `;` still counts as the statement.
        assert_eq!(selected(at("leg(3);") + 6), Some(("leg(3);".into(), 12)));
        // The sphere's `translate`, also from its second line's indent.
        assert_eq!(
            selected(at("  sphere") - 1),
            Some(("translate([0, 5, 0])…".into(), mesh.triangle_count() - 24))
        );
        // A module header makes no geometry by itself; other files neither.
        assert_eq!(selected(at("module table")), None);
        assert!(
            provenance
                .select_at(Path::new("other.scad"), at("cube(1)"))
                .is_none()
        );
    }

    #[test]
    fn selection_follows_its_code() {
        let file = Path::new("model.scad");
        let (mesh, provenance) = render(TABLE);
        let mut selection = provenance.select(second_leg(&mesh)).expect("selection");
        let (_, again) = render(TABLE);
        let kept = again
            .carry_over(&selection, &provenance, file, &[], None)
            .expect("kept");
        assert_eq!(
            (kept.level, kept.instance),
            (selection.level, selection.instance)
        );
        // Code moved down, a part of the chain changed, or put in a call.
        for new in [
            format!("// a new first line\n{TABLE}"),
            TABLE.replace("leg(3);", "leg(30);"),
            TABLE.replace("  leg(3);", "  rotate(5) leg(3);"),
        ] {
            let (_, moved) = render(&new);
            let edits = text_change(TABLE, &new);
            for level in 0..selection.links.len() {
                selection.level = level;
                let old = selection.current().location.summary();
                let kept = moved
                    .carry_over(&selection, &provenance, file, &edits, None)
                    .unwrap_or_else(|| panic!("lost {old} in {new}"));
                let expected = if new.contains("leg(30)") {
                    old.replace("leg(3)", "leg(30)")
                } else {
                    old
                };
                assert_eq!(kept.current().location.summary(), expected, "{new}");
                // Still the second leg, not the first.
                assert!(kept.links.iter().any(|l| {
                    let code = l.location.summary();
                    code == "leg(3);" || code == "leg(30);"
                }));
            }
        }
        // Removed.
        let new = TABLE.replace("  leg(3);\n", "");
        let (_, without) = render(&new);
        selection.level = 1;
        let edits = text_change(TABLE, &new);
        assert!(
            without
                .carry_over(&selection, &provenance, file, &edits, None)
                .is_none()
        );
    }

    #[test]
    fn objects_continue_in_the_same_copy() {
        let file = Path::new("model.scad");
        let old = "for (i = [0:2]) translate([10 * i, 0, 0]) cube(1);";
        let new = "sphere(1, $fn = 8);\nfor (i = [0:2]) translate([20 * i, 0, 0]) cube(1);";
        let ((_, older), (_, newer)) = (render(old), render(new));
        // The text changed in two places, one of them inside the loop.
        let edits = text_change(old, new);
        for copy in 0..3 {
            let found = newer.continuation(&older, copy, file, &edits);
            // The common beginning of the texts is empty, the common end is
            // `0 * i, 0, 0]) cube(1);`: the cube is followed.
            let (instance, motion) = found.expect("continued");
            assert_eq!(instance, copy + 1);
            let expected = DVec3::X * 10.0 * f64::from(copy);
            assert!(
                motion
                    .transform_vector3(DVec3::ONE)
                    .abs_diff_eq(DVec3::ONE, 1e-9)
            );
            let moved = motion.transform_point3(DVec3::ZERO);
            assert!(moved.abs_diff_eq(expected, 1e-9), "{moved}");
        }
    }

    #[test]
    fn clicking_again_goes_one_step_inside() {
        let file = Path::new("model.scad");
        let code = "translate([1, 0, 0]) difference() {\n  cube(10);\n  \
                    translate([5, 5, -1]) cylinder(h = 20, r = 2, $fn = 8);\n}";
        let (mesh, provenance) = render(code);
        let wall = (0..mesh.triangle_count())
            .find(|&i| {
                let inside = |p: &DVec3| (p.x - 6.0).hypot(p.y - 5.0) < 2.1;
                mesh.triangle(i).iter().all(inside)
            })
            .expect("a triangle of the hole");
        let mut selection = provenance.select(wall).expect("selection");
        selection.level = provenance.object_level(None, &selection, file);
        assert_eq!(selection.level, 0);
        let mut next = || {
            let level = provenance.object_level(Some(&selection), &selection, file);
            selection.level = level;
            selection.current().location.summary()
        };
        // `difference()` alone is all of the object: it is skipped.
        assert_eq!(
            next(),
            "translate([5, 5, -1]) cylinder(h = 20, r = 2, $fn = 8);"
        );
        assert!(next().starts_with("translate([1, 0, 0])"));
    }

    #[test]
    fn two_selections_part_where_their_code_does() {
        let (mesh, provenance) = render(TABLE);
        let leg = |far: bool| {
            let triangle = (0..mesh.triangle_count())
                .find(|&i| {
                    let mut corners = mesh.triangle(i).into_iter();
                    corners.all(|p| p.y < 2.0 && (p.x >= 3.0) == far)
                })
                .expect("a leg");
            provenance.select(triangle).expect("selection")
        };
        let (first, second) = (leg(false), leg(true));
        assert_eq!(first.parting(&second), Some(1));
        assert_eq!(first.links[1].location.summary(), "leg(0);");
        assert_eq!(second.links[1].location.summary(), "leg(3);");
        assert_eq!(first.parting(&first), None);
    }
}
