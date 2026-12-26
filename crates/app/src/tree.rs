//! The tree of the model: the objects the code makes, as a designer would list
//! them. Each row is a statement; moving, turning and coloring an object do
//! not make rows of their own, and the calls of the modules of the file open on
//! what is inside them.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{self, Align2, Rect, Sense, TextStyle, pos2, vec2};
use scad_syntax::TextRange;
use scad_syntax::ast::{InstantiationKind, ModuleDef, Name, Statement, StatementKind};

use crate::icons::Icon;
use crate::look::palette;
use crate::selection::{Provenance, Selection};

/// Modules can call each other many times: more rows are not listed.
const MOST_ROWS: usize = 3000;
/// Longest excerpt of the arguments, in characters.
const MOST_DETAIL: usize = 60;
const ROW_HEIGHT: f32 = 22.0;
const INDENT: f32 = 14.0;
const UNUSED: &str = "Not in the model now: its condition is false.";

/// Where the code of a row is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The whole statement.
    pub range: TextRange,
    /// The calls of modules it is reached through, outermost first.
    pub through: Vec<TextRange>,
}

#[derive(Debug, Clone, PartialEq)]
struct Row {
    icon: Icon,
    name: String,
    /// The arguments, and what is done to the object.
    detail: String,
    /// Turned off with `*`.
    disabled: bool,
    /// In a branch of an `if` that was not taken.
    unused: bool,
    target: Target,
    /// The statement and those in it that are shown by the same row.
    ranges: Vec<TextRange>,
    children: Vec<Row>,
}

/// The path to a row: its position among those next to it, at each level.
type Path = Vec<usize>;

#[derive(Default)]
pub struct Tree {
    /// Editor revision of the code the rows are of.
    revision: Option<u64>,
    rows: Vec<Row>,
    /// The model that says which rows are unused.
    generation: Option<u64>,
    /// The rows opened or closed by the user.
    toggled: HashMap<Path, bool>,
    /// The selected row, to notice when it changes.
    selected: Option<Path>,
}

impl Tree {
    /// Another file was opened.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Reads the code again when it has changed.
    pub fn update(&mut self, text: &str, revision: u64) {
        if self.revision != Some(revision) {
            self.revision = Some(revision);
            let before = std::mem::replace(&mut self.rows, rows_of(text));
            // Until the new code is evaluated.
            keep_unused(&before, &mut self.rows);
            self.generation = None;
        }
    }

    /// Tells the rows that are in the model from the branches that are not.
    /// `provenance` is that of the code last given to [`Self::update`].
    pub fn evaluated(&mut self, generation: u64, provenance: &Provenance, path: &std::path::Path) {
        if self.generation == Some(generation) {
            return;
        }
        self.generation = Some(generation);
        let evaluated = provenance.evaluated(path);
        mark_unused(&mut self.rows, evaluated.as_ref(), false);
    }

    /// Shows the tree of the code; returns the row that was clicked, followed
    /// by those it is in, from the nearest.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        text: &str,
        revision: u64,
        selection: Option<&Selection>,
    ) -> Option<Vec<Target>> {
        self.update(text, revision);
        if self.rows.is_empty() {
            ui.weak("The model is empty.");
            ui.add_space(4.0);
            ui.weak("Add a box, a cylinder or a sphere, or draw a sketch, with the buttons above.");
            return None;
        }
        let selected = selection.and_then(|s| find(&self.rows, s));
        let moved = selected != self.selected;
        self.selected = selected;
        if moved && let Some(path) = &self.selected {
            for length in 1..path.len() {
                self.toggled.insert(path[..length].to_vec(), true);
            }
        }

        let mut shown = Vec::new();
        self.list(&self.rows, &mut Vec::new(), &mut shown);
        let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if moved
            && let Some(index) = shown
                .iter()
                .position(|(p, _)| Some(p) == self.selected.as_ref())
        {
            // Brings the row into view, unless everything is.
            let (view, all) = (ui.available_height(), shown.len() as f32 * ROW_HEIGHT);
            if all > view {
                let middle = index as f32 * ROW_HEIGHT - (view - ROW_HEIGHT) / 2.0;
                area = area.vertical_scroll_offset(middle.clamp(0.0, all - view));
            }
        }
        let (mut toggle, mut clicked) = (None, None);
        ui.spacing_mut().item_spacing.y = 0.0;
        area.show_rows(ui, ROW_HEIGHT, shown.len(), |ui, visible| {
            for (path, row) in &shown[visible] {
                let open = (!row.children.is_empty()).then(|| self.is_open(path));
                match row_ui(ui, row, path, open, self.selected.as_ref() == Some(path)) {
                    RowEvent::None => {}
                    RowEvent::Toggle => toggle = Some((path.clone(), open != Some(true))),
                    RowEvent::Click => clicked = Some(self.targets(path)),
                }
            }
        });
        drop(shown);
        if let Some((path, open)) = toggle {
            self.toggled.insert(path, open);
        }
        clicked
    }

    /// The first two levels are open until the user closes them.
    fn is_open(&self, path: &Path) -> bool {
        self.toggled.get(path).copied().unwrap_or(path.len() <= 2)
    }

    fn list<'a>(&self, rows: &'a [Row], path: &mut Path, shown: &mut Vec<(Path, &'a Row)>) {
        for (index, row) in rows.iter().enumerate() {
            path.push(index);
            shown.push((path.clone(), row));
            if self.is_open(path) {
                self.list(&row.children, path, shown);
            }
            path.pop();
        }
    }

    fn targets(&self, path: &Path) -> Vec<Target> {
        let mut rows = &self.rows;
        let mut targets = Vec::new();
        for &index in path {
            let row = &rows[index];
            targets.push(row.target.clone());
            rows = &row.children;
        }
        targets.reverse();
        targets
    }
}

fn keep_unused(before: &[Row], rows: &mut [Row]) {
    if before.len() == rows.len() {
        for (before, row) in before.iter().zip(rows) {
            row.unused = before.unused;
            keep_unused(&before.children, &mut row.children);
        }
    }
}

/// Everything is in use when `evaluated` is not known. `branch`: the rows are
/// those of an `if`, of either branch.
fn mark_unused(rows: &mut [Row], evaluated: Option<&HashSet<TextRange>>, branch: bool) {
    for row in rows {
        let choice = row.icon == Icon::Condition;
        let missing = |all: &HashSet<TextRange>| !row.ranges.iter().any(|r| all.contains(r));
        row.unused = (choice || branch) && !row.disabled && evaluated.is_some_and(missing);
        // What is in a hull that was kept from before is not evaluated again.
        let whole = matches!(row.name.as_str(), "Hull" | "Minkowski");
        let below = evaluated.filter(|_| !whole && !row.unused);
        mark_unused(&mut row.children, below, choice);
        if row.unused {
            set_unused(&mut row.children);
        }
    }
}

fn set_unused(rows: &mut [Row]) {
    for row in rows {
        row.unused = true;
        set_unused(&mut row.children);
    }
}

/// The row of the selected code, or the nearest one around it.
fn find(rows: &[Row], selection: &Selection) -> Option<Path> {
    let ranges: Vec<TextRange> = selection.links.iter().map(|l| l.place().range).collect();
    let level = selection.level.min(ranges.len().saturating_sub(1));
    (0..=level)
        .rev()
        .find_map(|i| find_range(rows, ranges[i], &ranges, &mut Vec::new()))
}

fn find_range(
    rows: &[Row],
    wanted: TextRange,
    links: &[TextRange],
    path: &mut Path,
) -> Option<Path> {
    for (index, row) in rows.iter().enumerate() {
        path.push(index);
        if row.ranges.contains(&wanted) && row.target.through.iter().all(|r| links.contains(r)) {
            return Some(path.clone());
        }
        let found = find_range(&row.children, wanted, links, path);
        if found.is_some() {
            return found;
        }
        path.pop();
    }
    None
}

enum RowEvent {
    None,
    Toggle,
    Click,
}

fn row_ui(
    ui: &mut egui::Ui,
    row: &Row,
    path: &Path,
    open: Option<bool>,
    selected: bool,
) -> RowEvent {
    let size = vec2(ui.available_width(), ROW_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, &row.name));
    let palette = palette(ui);
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if selected || response.hovered() {
        let fill = if selected {
            palette.selection
        } else {
            palette.hover
        };
        painter.rect_filled(rect, 5.0, fill);
    }
    if selected {
        let mark = rect.with_max_x(rect.left() + 3.0).shrink2(vec2(0.0, 4.0));
        painter.rect_filled(mark, 1.5, palette.accent);
    }

    let left = rect.left() + 4.0 + INDENT * (path.len() - 1) as f32;
    let arrow = Rect::from_min_size(pos2(left, rect.top()), vec2(16.0, ROW_HEIGHT));
    if let Some(open) = open {
        let icon = if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        icon.paint(
            &painter,
            arrow,
            13.0,
            palette.secondary_text,
            palette.accent,
        );
    }
    let (color, accent) = if row.disabled || row.unused {
        let color = palette.secondary_text.gamma_multiply(0.7);
        (color, color)
    } else {
        (palette.text, palette.accent_soft)
    };
    let picture = arrow.translate(vec2(17.0, 0.0));
    let icon = if row.disabled { Icon::EyeOff } else { row.icon };
    icon.paint(&painter, picture, 16.0, color, accent);
    let name = painter.text(
        pos2(picture.right() + 6.0, rect.center().y),
        Align2::LEFT_CENTER,
        &row.name,
        TextStyle::Body.resolve(ui.style()),
        color,
    );
    let left = name.right() + 8.0;
    let quiet = if row.unused {
        color
    } else {
        palette.secondary_text
    };
    let mut job = LayoutJob::simple_singleline(
        row.detail.clone(),
        TextStyle::Small.resolve(ui.style()),
        quiet,
    );
    job.wrap = TextWrapping::truncate_at_width((rect.right() - left - 4.0).max(0.0));
    let detail = painter.layout_job(job);
    let elided = detail.elided;
    let at = pos2(left, rect.center().y - detail.size().y / 2.0);
    painter.galley(at, detail, quiet);
    let hint = match (elided, row.unused) {
        (false, false) => String::new(),
        (true, false) => row.detail.clone(),
        (false, true) => UNUSED.to_owned(),
        (true, true) => format!("{}\n{UNUSED}", row.detail),
    };
    let response = if hint.is_empty() {
        response
    } else {
        response.on_hover_text(hint)
    };

    if !response.clicked() {
        return RowEvent::None;
    }
    let on_arrow = response
        .interact_pointer_pos()
        .is_some_and(|p| open.is_some() && arrow.expand2(vec2(3.0, 0.0)).contains(p));
    if on_arrow || (open.is_some() && response.double_clicked()) {
        RowEvent::Toggle
    } else {
        RowEvent::Click
    }
}

// ---------------------------------------------------------- from the code

struct Reader<'a> {
    text: &'a str,
    modules: HashMap<Name, Rc<ModuleDef>>,
    left: usize,
}

fn rows_of(text: &str) -> Vec<Row> {
    let file = scad_syntax::parse(text).tree();
    let mut reader = Reader {
        text,
        modules: HashMap::new(),
        left: MOST_ROWS,
    };
    reader.learn(&file.statements);
    reader.rows(&file.statements, &[], &mut Vec::new())
}

/// What is done to an object without making another one.
fn done_by(name: &str) -> Option<&'static str> {
    Some(match name {
        "translate" => "moved",
        "rotate" => "rotated",
        "scale" | "resize" => "scaled",
        "mirror" => "mirrored",
        "multmatrix" => "transformed",
        "color" => "colored",
        "render" => "",
        _ => return None,
    })
}

/// The icon and the name of a module of OpenSCAD.
fn known(name: &str) -> Option<(Icon, &'static str)> {
    Some(match name {
        "cube" => (Icon::Box, "Box"),
        "cylinder" => (Icon::Cylinder, "Cylinder"),
        "sphere" => (Icon::Sphere, "Sphere"),
        "polyhedron" => (Icon::Polyhedron, "Polyhedron"),
        "square" => (Icon::Square, "Rectangle"),
        "circle" => (Icon::Circle, "Circle"),
        "polygon" => (Icon::Hexagon, "Polygon"),
        "text" => (Icon::Text, "Text"),
        "import" => (Icon::Import, "Imported file"),
        "surface" => (Icon::Import, "Surface"),
        "union" | "group" => (Icon::Union, "Union"),
        "difference" => (Icon::Difference, "Difference"),
        "intersection" => (Icon::Intersection, "Intersection"),
        "linear_extrude" => (Icon::Extrude, "Extrusion"),
        "rotate_extrude" => (Icon::Revolve, "Revolution"),
        "hull" => (Icon::Hull, "Hull"),
        "minkowski" => (Icon::Offset, "Minkowski"),
        "offset" => (Icon::Offset, "Offset"),
        "projection" => (Icon::Extrude, "Projection"),
        "for" | "intersection_for" => (Icon::Repeat, "Repeat"),
        "let" | "assign" => (Icon::Parameters, "With"),
        "children" => (Icon::Module, "Children"),
        "translate" => (Icon::Transform, "Move"),
        "rotate" => (Icon::Transform, "Rotate"),
        "scale" | "resize" => (Icon::Transform, "Scale"),
        "mirror" => (Icon::Transform, "Mirror"),
        "multmatrix" => (Icon::Transform, "Transform"),
        "color" => (Icon::Transform, "Color"),
        "render" => (Icon::Union, "Render"),
        _ => return None,
    })
}

impl Reader<'_> {
    /// Finds the modules, also those inside others.
    fn learn(&mut self, statements: &[Statement]) {
        for statement in statements {
            if let StatementKind::ModuleDef(module) = &statement.kind {
                self.modules.insert(module.name.clone(), module.clone());
                self.learn(&module.body);
            }
        }
    }

    fn rows(
        &mut self,
        statements: &[Statement],
        through: &[TextRange],
        inside: &mut Vec<Name>,
    ) -> Vec<Row> {
        statements
            .iter()
            .filter_map(|s| self.row(s, through, inside))
            .collect()
    }

    fn row(
        &mut self,
        statement: &Statement,
        through: &[TextRange],
        inside: &mut Vec<Name>,
    ) -> Option<Row> {
        let StatementKind::Instantiation(mut shown) = statement.kind.clone() else {
            return None;
        };
        self.left = self.left.checked_sub(1)?;
        let mut disabled = shown.modifiers.disable;
        let mut ranges = vec![statement.span];
        let mut done: Vec<&str> = Vec::new();
        // Down to the object that is moved, turned, colored…
        while let InstantiationKind::Call { name, children, .. } = &shown.kind
            && let Some(how) = done_by(name)
            && let [child] = children.as_slice()
            && let StatementKind::Instantiation(inner) = &child.kind
        {
            if !how.is_empty() && !done.contains(&how) {
                done.push(how);
            }
            disabled |= inner.modifiers.disable;
            ranges.push(child.span);
            shown = inner.clone();
        }

        let (icon, name, arguments, children) = match &shown.kind {
            InstantiationKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let mut children = self.rows(then_branch, through, inside);
                let otherwise = else_branch.as_deref().unwrap_or(&[]);
                children.extend(self.rows(otherwise, through, inside));
                // It only prints messages.
                if children.is_empty() {
                    return None;
                }
                let condition = self.excerpt(condition.span);
                (Icon::Condition, "If".to_owned(), condition, children)
            }
            InstantiationKind::Call {
                name,
                args,
                children,
                ..
            } => {
                if matches!(name.as_str(), "echo" | "assert") && children.is_empty() {
                    return None;
                }
                let arguments = match (args.first(), args.last()) {
                    (Some(a), Some(b)) => self.excerpt(a.span.cover(b.span)),
                    _ => String::new(),
                };
                let module = self.modules.get(name).cloned();
                let mut rows = Vec::new();
                if let Some(module) = &module
                    && !inside.contains(name)
                {
                    let mut through = through.to_vec();
                    through.extend(ranges.last());
                    inside.push(name.clone());
                    rows = self.rows(&module.body, &through, inside);
                    inside.pop();
                }
                rows.extend(self.rows(children, through, inside));
                // A module of the file can have the name of a known one.
                let (icon, name) = known(name)
                    .filter(|_| module.is_none())
                    .map_or((Icon::Module, name.to_string()), |(icon, name)| {
                        (icon, name.to_owned())
                    });
                (icon, name, arguments, rows)
            }
        };
        let mut detail = arguments;
        for how in done {
            if !detail.is_empty() {
                detail.push_str(" · ");
            }
            detail.push_str(how);
        }
        Some(Row {
            icon,
            name,
            detail,
            disabled,
            unused: false,
            target: Target {
                range: statement.span,
                through: through.to_vec(),
            },
            ranges,
            children,
        })
    }

    /// The code of a range on one line, shortened.
    fn excerpt(&self, range: TextRange) -> String {
        let code = self.text.get(std::ops::Range::<usize>::from(range));
        let words: Vec<&str> = code.unwrap_or("").split_whitespace().collect();
        let line = words.join(" ");
        match line.char_indices().nth(MOST_DETAIL) {
            Some((end, _)) => format!("{}…", &line[..end]),
            None => line,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names of the rows, indented, with their details.
    fn outline(text: &str) -> Vec<String> {
        fn write(rows: &[Row], depth: usize, lines: &mut Vec<String>) {
            for row in rows {
                let line = format!("{}{} | {}", "  ".repeat(depth), row.name, row.detail);
                lines.push(line);
                write(&row.children, depth + 1, lines);
            }
        }
        let mut lines = Vec::new();
        write(&rows_of(text), 0, &mut lines);
        lines
    }

    #[test]
    fn moved_objects_are_one_row() {
        let text = "h = 5;\ndifference() {\n  cube([10, 10, h]);\n  color(\"red\") \
                    translate([1, 2, 3]) rotate(90) translate([1, 0, 0])\n    cylinder(h = \
                    9,\n      d = 3);\n}\n";
        assert_eq!(
            outline(text),
            [
                "Difference | ",
                "  Box | [10, 10, h]",
                "  Cylinder | h = 9, d = 3 · colored · moved · rotated",
            ]
        );
        let rows = rows_of(text);
        let moved = &rows[0].children[1];
        assert!(text[std::ops::Range::<usize>::from(moved.target.range)].starts_with("color"));
        assert_eq!(moved.ranges.len(), 5);
    }

    #[test]
    fn a_move_of_several_objects_is_a_group() {
        let text = "translate([1, 0, 0]) { cube(1); sphere(2); }";
        assert_eq!(
            outline(text),
            ["Move | [1, 0, 0]", "  Box | 1", "  Sphere | 2"]
        );
    }

    #[test]
    fn modules_open_on_their_code() {
        let text = "module leg(h) { translate([0, 0, h]) cube(h); }\nmodule table() { leg(1); \
                    leg(2); echo(3); }\ntable();\n*leg(3);\n";
        assert_eq!(
            outline(text),
            [
                "table | ",
                "  leg | 1",
                "    Box | h · moved",
                "  leg | 2",
                "    Box | h · moved",
                "leg | 3",
                "  Box | h · moved",
            ]
        );
        let rows = rows_of(text);
        assert!(rows[1].disabled);
        // The same cube, reached in different ways.
        let [first, second] = [0, 1].map(|i| &rows[0].children[i].children[0].target);
        assert_eq!(first.range, second.range);
        assert_ne!(first.through, second.through);
    }

    #[test]
    fn branches_not_taken_are_unused() {
        use scad_eval::{EvalOptions, Evaluator};

        let text = "module a() cube(1);\nif (true) a(); else sphere(1);\nif (false) { a(); }\n\
                    if (true) echo(1);\ndifference() { a(); if (false) cube(2); }\n";
        let path = std::path::Path::new("model.scad");
        let mut evaluator = Evaluator::new(EvalOptions::default());
        let (nodes, error) = evaluator.run(path, text);
        assert!(error.is_none());
        let mut output = mesher::render(&nodes, &mesher::RenderOptions::default()).expect("render");
        let provenance = Provenance::take(&mut output, &evaluator).expect("provenance");

        fn unused(rows: &[Row], lines: &mut Vec<(String, bool)>) {
            for row in rows {
                lines.push((row.name.clone(), row.unused));
                unused(&row.children, lines);
            }
        }
        let mut tree = Tree::default();
        tree.update(text, 1);
        tree.evaluated(1, &provenance, path);
        let expected = [
            ("If", false),
            ("a", false),
            ("Box", false),
            ("Sphere", true),
            ("If", true),
            ("a", true),
            ("Box", true),
            ("Difference", false),
            ("a", false),
            ("Box", false),
            ("If", true),
            ("Box", true),
        ]
        .map(|(name, unused)| (name.to_owned(), unused));
        let mut lines = Vec::new();
        unused(&tree.rows, &mut lines);
        assert_eq!(lines, expected);
        // A comment changes nothing before the next evaluation.
        tree.update(&format!("// mine\n{text}"), 2);
        lines.clear();
        unused(&tree.rows, &mut lines);
        assert_eq!(lines, expected);
    }

    #[test]
    fn branches_without_else_and_recursion_are_listed() {
        let text = "module m(n) { if (n > 0) { cube(n); m(n - 1); } }\nm(3);";
        assert_eq!(
            outline(text),
            ["m | 3", "  If | n > 0", "    Box | n", "    m | n - 1"]
        );
    }

    #[test]
    fn many_calls_do_not_make_endless_trees() {
        let mut text = String::from("module m0() { cube(1); }\n");
        for i in 1..30 {
            text.push_str(&format!("module m{i}() {{ m{0}(); m{0}(); }}\n", i - 1));
        }
        text.push_str("m29();\n");
        assert!(outline(&text).len() <= MOST_ROWS);
    }
}
