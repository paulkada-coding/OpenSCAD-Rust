//! Main window: menus, code editor, model info panel, console, status bar
//! and the 3D viewport. `.scad` code is evaluated in the background from the
//! editor's text, while typing and when the file (or its includes) changes
//! on disk.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context as _;
use eframe::egui::{self, Key, KeyboardShortcut, Modifiers};
use eframe::egui_wgpu;
use geometry::glam::{DMat4, DVec3};
use geometry::{Aabb, Mesh};
use mesh_io::StlFormat;
use mesher::{RenderOutput, Shape};
use render::{LayerKind, LayerMesh, PreparedLayer, Projection, ViewPreset};
use scad_syntax::TextRange;
use scad_syntax::edit::{TextEdit, apply_edits, text_change};

use crate::customizer::{self, CustomizerEvent, CustomizerState, PersistedCustomizer};
use crate::editor::{self, Editor, EditorEvent};
use crate::elements::{Click, Elements, PickMode};
use crate::icons::Icon;
use crate::look;
use crate::selection::{self, Provenance, Selection, SelectionEvent};
use crate::settings::{self, FrameRate, Layout, PanelSide, Settings, Tab};
use crate::tools::{Blocked, Change, ToolEvent, Tools, View, ViewResult};
use crate::tree::{self, Tree};
use crate::update::{self, InstallMode, UpdateEvent, UpdateManager, UpdatePersistence};
use crate::worker::{ConsoleLine, JobResult, LineKind, Worker, modified_time};
use viewer::{PickRay, Viewport, ViewportResponse};

const NEW: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::N);
const OPEN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::O);
const SAVE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::S);
const EXPORT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::E);
const EXPORT_3MF: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::E);
const UNDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Z);
const REDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Y);
const REDO_SHIFT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Z);
const RELOAD: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::F5);
const FIT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::F);
const CLEAR_SELECTION: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::Escape);

/// How often open files are checked for changes on disk.
const WATCH_INTERVAL: Duration = Duration::from_millis(500);
/// Smallest widths, in points: of the panels at the sides, and of the 3D view
/// while the panels can still shrink.
const LEFT_MIN: f32 = 200.0;
const RIGHT_MIN: f32 = 240.0;
const VIEW_MIN: f32 = 340.0;
/// Side of the view cube.
const CUBE: f32 = 116.0;
/// Width of the settings of a tool.
const CARD_WIDTH: f32 = 248.0;
/// Height of the bar on the 3D view, with the space around it.
const BAR: f32 = 52.0;
/// Between what floats on the 3D view and its border.
const GAP: f32 = 8.0;

/// What File → Export writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExportFormat {
    Stl(StlFormat),
    ThreeMf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DocumentKind {
    Scad,
    /// A mesh file (STL, OFF, 3MF): geometry only, no code.
    Mesh,
}

/// Measurements of the displayed geometry.
struct Stats {
    bounds: Aabb,
    triangles: usize,
    vertices: usize,
    /// Volume and area are meaningful for solids only.
    volume: Option<f64>,
    area: f64,
}

impl Stats {
    fn of(mesh: &Mesh, solid: bool) -> Self {
        Self {
            bounds: mesh.bounds(),
            triangles: mesh.triangle_count(),
            vertices: mesh.vertices.len(),
            volume: solid.then(|| mesh.volume()),
            area: mesh.surface_area(),
        }
    }
}

/// A change made by a tool, until the model made from it arrives.
struct Followed {
    /// Editor revision of the changed text.
    revision: u64,
    edits: Vec<TextEdit>,
    /// The statement to select, in the changed text.
    statement: Option<TextRange>,
    /// The selected face continues on that statement, this far.
    moved: Option<DVec3>,
    /// What was done, for the status bar.
    done: String,
}

struct Document {
    path: PathBuf,
    kind: DocumentKind,
    /// The code (`.scad` only).
    editor: Option<Editor>,
    /// Editor revision of the code evaluated last.
    evaluated_revision: u64,
    /// The code being evaluated.
    submitted: String,
    /// The code behind the displayed model.
    model_text: String,
    /// Identifies the displayed model: the evaluation that made it.
    generation: u64,
    /// The last evaluation had errors.
    failed: bool,
    followed: Option<Followed>,
    /// The exportable solid, when the result is 3D.
    solid: Option<Mesh>,
    /// The filled drawing, when the result is 2D.
    flat: Option<Mesh>,
    /// Color of each triangle of the model (outermost `color()`), empty when
    /// nothing is colored: written to 3MF exports.
    colors: Vec<Option<[f64; 4]>>,
    /// Which code produced each triangle of the model (`.scad` only).
    provenance: Option<Provenance>,
    /// The picked code, highlighted in the viewport.
    selection: Option<Selection>,
    /// Another object, picked with Shift to combine it with the first.
    second: Option<Selection>,
    is_planar: bool,
    stats: Option<Stats>,
    /// Files to watch, with the modification time last seen.
    dependencies: Vec<(PathBuf, Option<SystemTime>)>,
    /// Generation of the evaluation in progress, if any.
    pending: Option<u64>,
    /// The camera is framed once, on the first result, and then left alone
    /// so reloads while editing do not move the view.
    framed: bool,
    timings: Option<(Duration, Duration)>,
}

impl Document {
    fn new(path: PathBuf, kind: DocumentKind, editor: Option<Editor>) -> Self {
        Self {
            dependencies: vec![(path.clone(), modified_time(&path))],
            path,
            kind,
            editor,
            evaluated_revision: 0,
            submitted: String::new(),
            model_text: String::new(),
            generation: 0,
            failed: false,
            followed: None,
            solid: None,
            flat: None,
            colors: Vec::new(),
            provenance: None,
            selection: None,
            second: None,
            is_planar: false,
            stats: None,
            pending: None,
            framed: false,
            timings: None,
        }
    }

    /// What clicks select: the solid, or the filled 2D drawing.
    fn model(&self) -> Option<&Mesh> {
        self.solid.as_ref().or(self.flat.as_ref())
    }
}

struct PendingMesh {
    path: PathBuf,
    /// The mesh, and how the 3D view shows it.
    result: Receiver<Result<(Mesh, PreparedLayer), String>>,
}

enum Status {
    Info(String),
    Error(String),
}

/// What to do once the unsaved changes question is answered.
#[derive(Debug, Clone)]
enum AfterUnsaved {
    Open(PathBuf),
    Quit,
    InstallUpdate {
        installer_path: PathBuf,
        temp_dir: PathBuf,
    },
}

pub struct ViewerApp {
    render_state: egui_wgpu::RenderState,
    viewport: Viewport,
    /// Face and edge selection (the Code mode uses `Document::selection`).
    elements: Elements,
    tools: Tools,
    worker: Worker,
    document: Option<Document>,
    customizer: Option<CustomizerState>,
    persisted_customizer: PersistedCustomizer,
    tree: Tree,
    loading_mesh: Option<PendingMesh>,
    console: Vec<ConsoleLine>,
    /// Asking whether to save the code before opening another file or quitting.
    unsaved_prompt: Option<AfterUnsaved>,
    /// The user chose to quit without saving (or saved).
    close_confirmed: bool,
    last_watch: Instant,
    status: Status,
    gpu_name: String,
    settings: Settings,
    settings_open: bool,
    about_open: bool,
    mouse_help_open: bool,
    logo: Option<egui::TextureHandle>,
    update: UpdateManager,
}

impl ViewerApp {
    pub fn new(cc: &eframe::CreationContext<'_>, initial: Option<PathBuf>) -> anyhow::Result<Self> {
        let render_state = cc
            .wgpu_render_state
            .clone()
            .context("wgpu render state is not available")?;
        let info = render_state.adapter.get_info();
        let gpu_name = format!("{} · {:?}", info.name, info.backend);
        log::info!("GPU: {gpu_name}");

        let settings = Settings::load(cc.storage);
        look::apply(&cc.egui_ctx);
        let mut update = UpdateManager::new(UpdatePersistence::load(cc.storage));
        if settings.check_updates_at_startup {
            update.maybe_start_startup_check(&cc.egui_ctx);
        }

        let mut app = Self {
            viewport: Viewport::new(&render_state.device),
            elements: Elements::default(),
            tools: Tools::default(),
            render_state,
            worker: Worker::spawn(cc.egui_ctx.clone()),
            document: None,
            customizer: None,
            persisted_customizer: PersistedCustomizer::load(cc.storage),
            tree: Tree::default(),
            loading_mesh: None,
            console: Vec::new(),
            unsaved_prompt: None,
            close_confirmed: false,
            last_watch: Instant::now(),
            status: Status::Info("Ready".into()),
            gpu_name,
            settings,
            settings_open: false,
            about_open: false,
            mouse_help_open: false,
            logo: load_logo(&cc.egui_ctx),
            update,
        };
        if let Some(path) = initial {
            app.open(path, &cc.egui_ctx);
        }
        Ok(app)
    }

    // ------------------------------------------------------------ opening

    fn has_unsaved_code(&self) -> bool {
        self.document
            .as_ref()
            .and_then(|d| d.editor.as_ref())
            .is_some_and(Editor::is_dirty)
    }

    /// Opens a file, first asking about unsaved changes to the code.
    fn request_open(&mut self, path: PathBuf, ctx: &egui::Context) {
        if self.has_unsaved_code() {
            self.unsaved_prompt = Some(AfterUnsaved::Open(path));
        } else {
            self.open(path, ctx);
        }
    }

    fn open(&mut self, path: PathBuf, ctx: &egui::Context) {
        if !has_extension(&path, "scad") {
            self.start_mesh_loading(path, ctx);
            return;
        }
        let editor = match Editor::open(&path) {
            Ok(editor) => editor,
            Err(err) => {
                self.status = Status::Error(format!("Cannot read '{}': {err}", path.display()));
                return;
            }
        };
        if let Some(prev) = &self.customizer {
            prev.persist_into(&mut self.persisted_customizer);
        }
        self.console.clear();
        self.customizer = Some(CustomizerState::load_for_file(
            &path,
            editor.text(),
            &self.persisted_customizer,
        ));
        self.document = Some(Document::new(path, DocumentKind::Scad, Some(editor)));
        self.viewport.clear(&self.render_state.device);
        self.tree.clear();
        // An empty file is seen from the default point of view.
        self.viewport.fit();
        self.elements.model_changed();
        self.tools.document_changed();
        self.evaluate();
    }

    /// Evaluates the code in the editor (or the file, for a file that cannot
    /// be edited) with the Customizer's values.
    fn evaluate(&mut self) {
        let Some(doc) = &mut self.document else {
            return;
        };
        let defines = self
            .customizer
            .as_ref()
            .map_or_else(Vec::new, CustomizerState::active_defines);
        let (source, revision) = doc.editor.as_mut().map_or((None, 0), |editor| {
            editor.clear_pending_change();
            editor.text().clone_into(&mut doc.submitted);
            (editor.source(), editor.revision())
        });
        let generation = self
            .worker
            .submit(doc.path.clone(), source, revision, defines);
        doc.pending = Some(generation);
        self.status = Status::Info(format!("Evaluating {}…", file_name(&doc.path)));
    }

    /// Re-reads the parameters from the code and evaluates it.
    fn code_changed(&mut self) {
        if let (Some(cust), Some(editor)) = (
            &mut self.customizer,
            self.document.as_ref().and_then(|d| d.editor.as_ref()),
        ) {
            cust.reload_from_source(editor.text());
        }
        self.evaluate();
    }

    /// F5: renders again, picking up changes on disk the editor has no
    /// edits against.
    fn reload(&mut self, ctx: &egui::Context) {
        let Some(doc) = &mut self.document else {
            return;
        };
        match doc.kind {
            DocumentKind::Scad => {
                if let Some(editor) = &mut doc.editor
                    && !editor.is_dirty()
                    && editor.disk_changed()
                    && let Err(err) = editor.reload_from_disk()
                {
                    self.status = Status::Error(format!("Cannot read the file: {err}"));
                }
                self.code_changed();
            }
            DocumentKind::Mesh => {
                let path = doc.path.clone();
                self.start_mesh_loading(path, ctx);
            }
        }
    }

    fn save(&mut self) {
        let Some(editor) = self.document.as_mut().and_then(|d| d.editor.as_mut()) else {
            return;
        };
        let name = file_name(editor.path());
        match editor.save() {
            Ok(()) => {
                self.code_changed();
                self.status = Status::Info(format!("Saved {name}"));
            }
            Err(err) => self.status = Status::Error(format!("Cannot save {name}: {err}")),
        }
    }

    fn start_mesh_loading(&mut self, path: PathBuf, ctx: &egui::Context) {
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let source = path.clone();
        std::thread::spawn(move || {
            let _ = sender.send(read_mesh_file(&source).map(|mesh| {
                let layer = PreparedLayer::new(&LayerMesh {
                    kind: LayerKind::Model,
                    mesh: &mesh,
                    colors: None,
                });
                (mesh, layer)
            }));
            ctx.request_repaint();
        });
        self.status = Status::Info(format!("Loading {}…", file_name(&path)));
        self.loading_mesh = Some(PendingMesh {
            path,
            result: receiver,
        });
    }

    fn poll_mesh_loading(&mut self) {
        let Some(pending) = &self.loading_mesh else {
            return;
        };
        let outcome = match pending.result.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.status = Status::Error("loading interrupted".into());
                self.loading_mesh = None;
                return;
            }
        };
        let path = pending.path.clone();
        self.loading_mesh = None;

        match outcome {
            Ok((mesh, layer)) => {
                let reloading = self
                    .document
                    .as_ref()
                    .is_some_and(|d| d.path == path && d.kind == DocumentKind::Mesh);
                if !reloading {
                    self.tools.document_changed();
                    if let Some(prev) = &self.customizer {
                        prev.persist_into(&mut self.persisted_customizer);
                    }
                    self.customizer = None;
                    self.console.clear();
                    self.document = Some(Document::new(path.clone(), DocumentKind::Mesh, None));
                }
                self.status = Status::Info(format!(
                    "Opened {} ({} triangles)",
                    file_name(&path),
                    mesh.triangle_count()
                ));
                self.show_geometry(&[layer]);
                self.elements.model_changed();
                if let Some(doc) = &mut self.document {
                    doc.dependencies = vec![(path.clone(), modified_time(&path))];
                    doc.stats = Some(Stats::of(&mesh, true));
                    doc.is_planar = false;
                    doc.solid = Some(mesh);
                    doc.colors = Vec::new();
                }
            }
            Err(err) => {
                self.status = Status::Error(format!("{}: {err}", file_name(&path)));
            }
        }
    }

    // ------------------------------------------------------ evaluation

    fn poll_worker(&mut self) {
        while let Ok(result) = self.worker.results.try_recv() {
            let current = self
                .document
                .as_ref()
                .is_some_and(|d| d.pending == Some(result.generation) && d.path == result.path);
            if current {
                self.apply_result(result);
            }
        }
    }

    fn apply_result(&mut self, result: JobResult) {
        self.console = result.console;
        let name = file_name(&result.path);
        let Some(doc) = &mut self.document else {
            return;
        };
        doc.pending = None;
        doc.dependencies = result.dependencies;
        doc.evaluated_revision = result.revision;
        let followed = doc
            .followed
            .take()
            .filter(|f| f.revision == result.revision);
        doc.failed = result.output.is_none();
        if let Some(editor) = &mut doc.editor {
            editor.set_marks(result.revision, &result.marks);
        }

        let Some(output) = result.output else {
            // Keep showing the last good geometry while the file is fixed.
            self.status = Status::Error(format!("{name}: error, see console"));
            self.settings.layout.console = true;
            return;
        };
        doc.timings = Some((result.eval_time, result.mesh_time));
        let has_errors = self.console.iter().any(|l| l.kind == LineKind::Error);
        let timing = format!(
            "eval {} ms · mesh {} ms",
            result.eval_time.as_millis(),
            result.mesh_time.as_millis()
        );
        doc.failed = has_errors;
        let what = followed.as_ref().map_or(&name, |f| &f.done);
        self.status = if has_errors {
            Status::Error(format!("{name}: error, see console ({timing})"))
        } else {
            Status::Info(format!("{what} · {timing}"))
        };

        let (model, solid) = match &output.shape {
            Shape::Solid(mesh) => (Some(mesh), true),
            Shape::Planar { fill, .. } => (Some(fill), false),
            Shape::Empty => (None, false),
        };
        doc.stats = model.filter(|m| !m.is_empty()).map(|m| Stats::of(m, solid));
        doc.is_planar = matches!(output.shape, Shape::Planar { .. });
        doc.solid = match &output.shape {
            Shape::Solid(mesh) if !mesh.is_empty() => Some(mesh.clone()),
            _ => None,
        };
        doc.flat = match &output.shape {
            Shape::Planar { fill, .. } if !fill.is_empty() => Some(fill.clone()),
            _ => None,
        };
        doc.colors = result.colors;
        let has_model = doc.model().is_some();
        let older = std::mem::replace(&mut doc.provenance, result.provenance.filter(|_| has_model));
        doc.generation = result.generation;
        // What was selected is found again in the new model, following its code
        // through what changed in the text.
        let edits = followed.as_ref().map_or_else(
            || text_change(&doc.model_text, &doc.submitted),
            |f| f.edits.clone(),
        );
        doc.model_text = std::mem::take(&mut doc.submitted);
        let (old, second) = (doc.selection.take(), doc.second.take());
        if let (Some(provenance), Some(older)) = (&doc.provenance, &older) {
            let carry = |s: &Selection, statement: Option<TextRange>| {
                provenance.carry_over(s, older, &doc.path, &edits, statement)
            };
            // The face that was pulled may now be on a new object.
            let beside = followed.as_ref().and_then(|f| {
                let new = provenance.select_statement(&doc.path, f.statement?)?;
                Some((new.instance, DMat4::from_translation(f.moved?)))
            });
            let continuation = |instance: u32| {
                beside.or_else(|| provenance.continuation(older, instance, &doc.path, &edits))
            };
            let gone = followed.as_ref().is_some_and(|f| f.statement.is_none());
            if gone || doc.solid.is_none() {
                // The faces and edges it was about are gone; a 2D drawing has
                // none.
                self.elements.model_changed();
            } else {
                self.elements.model_updated(continuation);
            }
            if followed.is_none() {
                doc.selection = old.as_ref().and_then(|s| carry(s, None));
                doc.second = second.as_ref().and_then(|s| carry(s, None));
            } else if let (Some(old), Some(range)) =
                (&old, followed.as_ref().and_then(|f| f.statement))
            {
                doc.selection = carry(old, Some(range));
            }
        } else {
            self.elements.model_changed();
        }
        // Nothing was selected before, as when the first object is inserted.
        if doc.selection.is_none()
            && let Some(range) = followed.as_ref().and_then(|f| f.statement)
        {
            let provenance = doc.provenance.as_ref();
            doc.selection = provenance.and_then(|p| p.select_statement(&doc.path, range));
        }
        // An empty file is framed once it has something in it.
        let frame = !doc.framed && doc.stats.is_some();
        doc.framed |= frame;

        self.show_geometry(&result.layers);
        self.update_highlight(followed.is_some());
        if frame {
            self.viewport.fit();
        }
    }

    fn show_geometry(&mut self, layers: &[PreparedLayer]) {
        let fit = self
            .document
            .as_ref()
            .is_some_and(|d| d.kind == DocumentKind::Mesh);
        self.viewport
            .set_prepared(&self.render_state.device, layers, fit);
    }

    // ---------------------------------------------------------- selection

    /// Handles the mouse over the 3D view, according to the selection mode.
    fn handle_viewport(&mut self, response: ViewportResponse, ctx: &egui::Context) {
        if self.elements.mode() == PickMode::Code {
            if let Some(ray) = response.click {
                self.pick(ray, response.shift);
            }
            return;
        }
        if let Some(doc) = &mut self.document {
            let labels = doc.provenance.as_ref().map(Provenance::triangle_labels);
            // The code follows the face or edge that was selected.
            if self.elements.prepare(doc.solid.as_ref(), labels, ctx) {
                doc.selection = None;
                self.update_highlight(false);
            }
        }
        self.elements.hover(response.hover);
        if let Some(ray) = response.click {
            self.pick_element(ray, response.shift);
        }
        let device = &self.render_state.device;
        if self.elements.show_highlights(&mut self.viewport, device) {
            ctx.request_repaint();
        }
    }

    /// Selects the clicked face or edge, and shows its code.
    fn pick_element(&mut self, ray: PickRay, extend: bool) {
        let most = self.tools.most_elements();
        let click = self.elements.click(&ray, extend, most);
        let Some(doc) = &mut self.document else {
            return;
        };
        match click {
            Click::NotReady | Click::Unchanged => {}
            Click::Cleared => {
                doc.followed = None;
                doc.selection = None;
                self.update_highlight(false);
            }
            Click::Selected { triangle } => {
                doc.followed = None;
                doc.selection = doc.provenance.as_ref().and_then(|p| p.select(triangle));
                self.update_highlight(true);
            }
        }
    }

    fn set_pick_mode(&mut self, mode: PickMode) {
        let device = &self.render_state.device;
        self.elements.set_mode(mode, &mut self.viewport, device);
        self.tools.mode_changed(mode);
        if let Some(doc) = &mut self.document {
            doc.selection = None;
            doc.second = None;
        }
        self.update_highlight(false);
    }

    /// Selects the code that produced the clicked triangle; a click beside
    /// the model clears the selection. With `extend` (Shift), selects a second
    /// object next to the first.
    fn pick(&mut self, ray: PickRay, extend: bool) {
        let whole_objects = self.tools.is_active();
        let Some(doc) = &mut self.document else {
            return;
        };
        let hit = doc
            .model()
            .and_then(|mesh| mesh.raycast(ray.origin, ray.direction));
        let Some(hit) = hit else {
            if !extend && doc.selection.take().is_some() {
                doc.second = None;
                doc.followed = None;
                self.update_highlight(false);
            }
            return;
        };
        let selection = match (&doc.provenance, doc.kind) {
            (Some(provenance), _) => provenance.select(hit.triangle),
            (None, DocumentKind::Mesh) => {
                self.status = Status::Info(
                    "Mesh files (STL, OFF, 3MF) do not record the code of the model".into(),
                );
                return;
            }
            (None, DocumentKind::Scad) => None,
        };
        let Some(mut selection) = selection else {
            self.status = Status::Info("No source information for this part of the model".into());
            return;
        };
        if whole_objects
            && (!extend || doc.selection.is_none())
            && let Some(provenance) = &doc.provenance
        {
            selection.level =
                provenance.object_level(doc.selection.as_ref(), &selection, &doc.path);
        }
        self.select(selection, extend);
    }

    /// Selects some code of the model; with `extend`, as the second object.
    fn select(&mut self, mut selection: Selection, extend: bool) {
        let Some(doc) = &mut self.document else {
            return;
        };
        let first = doc.selection.as_mut().filter(|_| extend);
        let extends = first.is_some();
        if let Some(first) = first {
            // Both as the objects they are in the block that has them.
            let Some(level) = first.parting(&selection) else {
                self.status = Status::Info("The same code makes both objects".into());
                return;
            };
            first.level = level;
            first.chosen = true;
            selection.level = level;
        }
        let link = selection.current();
        self.status = Status::Info(format!(
            "{} — {}",
            link.location.summary(),
            link.location.describe()
        ));
        doc.followed = None;
        if extends {
            doc.second = Some(selection);
        } else {
            doc.selection = Some(selection);
            doc.second = None;
        }
        self.update_highlight(true);
    }

    /// A row of the tree was clicked: selects its code, or that of the nearest
    /// row around it that made something.
    fn select_row(&mut self, targets: &[tree::Target], extend: bool) {
        // In the other modes the code is that of the selected face or edge.
        if self.elements.mode() != PickMode::Code {
            self.set_pick_mode(PickMode::Code);
        }
        let Some(doc) = &mut self.document else {
            return;
        };
        let current = |editor: &Editor| doc.evaluated_revision == editor.revision();
        if !doc.editor.as_ref().is_some_and(current) {
            return;
        }
        let find = |t: &tree::Target| {
            let provenance = doc.provenance.as_ref()?;
            provenance.select_through(&doc.path, &t.through, t.range)
        };
        let found = targets
            .iter()
            .enumerate()
            .find_map(|(i, t)| Some((i, find(t)?)));
        let exact = matches!(found, Some((0, _)));
        if let Some((_, selection)) = found {
            self.select(selection, extend);
        }
        // Code without a shape of its own in the model, as the drawing inside
        // an extrusion, is shown in the editor.
        if !exact
            && let Some(target) = targets.first()
            && let Some(editor) = self.document.as_mut().and_then(|d| d.editor.as_mut())
        {
            editor.show_picked(Some(target.range.into()), true);
        }
    }

    fn handle_selection_event(&mut self, event: SelectionEvent) {
        let Some(doc) = &mut self.document else {
            return;
        };
        if matches!(event, SelectionEvent::None) {
            return;
        }
        doc.second = None;
        doc.followed = None;
        match event {
            SelectionEvent::None => {}
            SelectionEvent::Level(level) => {
                if let Some(selection) = &mut doc.selection {
                    selection.level = level;
                    selection.chosen = true;
                }
                self.update_highlight(true);
            }
            SelectionEvent::Clear => {
                doc.selection = None;
                self.elements.clear_selection();
                self.update_highlight(false);
            }
        }
    }

    /// Sends the triangles of the selected code to the viewport (in the Code
    /// mode), and shows the code in the editor (with `reveal`, also moving
    /// the cursor there).
    fn update_highlight(&mut self, reveal: bool) {
        let device = &self.render_state.device;
        let code_mode = self.elements.mode() == PickMode::Code;
        let Some(doc) = &mut self.document else {
            self.viewport.set_selection(device, None);
            return;
        };
        let second = doc.second.as_ref().map(|s| s.current().source);
        let model = doc.solid.as_ref().or(doc.flat.as_ref());
        let highlight = match (&mut doc.selection, &doc.provenance, model) {
            (Some(selection), Some(provenance), Some(model)) => {
                let mut sources = vec![selection.current().source];
                sources.extend(second);
                let mesh = provenance.highlight(model, &sources);
                selection.triangles = mesh.triangle_count();
                Some(mesh)
            }
            _ => None,
        };
        // In the other modes the blue is for the selected faces and edges.
        if code_mode {
            self.viewport.set_selection(device, highlight.as_ref());
            self.tools.highlight_replaced();
        }

        // The code is shown in the editor when it is in the edited file and
        // the text has not changed since it was evaluated.
        let Some(editor) = &mut doc.editor else {
            return;
        };
        let picked = doc
            .selection
            .as_ref()
            .map(Selection::current)
            .filter(|link| link.location.path == doc.path)
            .filter(|_| doc.evaluated_revision == editor.revision())
            .map(|link| link.source.start as usize..link.source.end as usize);
        editor.show_picked(picked, reveal);
    }

    // -------------------------------------------------------------- tools

    /// Starts a tool of the toolbar, or leaves it if it is the one in use.
    fn choose_tool(&mut self, index: usize) {
        if self.tools.is_current(index) {
            self.tools.leave();
            return;
        }
        // The code of the selected face or edge is the object to change.
        let mode = self.tools.pick_mode(index);
        if self.elements.mode() != mode {
            let selection = self.document.as_mut().and_then(|d| d.selection.take());
            self.set_pick_mode(mode);
            if let Some(doc) = &mut self.document {
                doc.selection = selection;
            }
        }
        // Tools begin with the whole object, unless a part of it was chosen.
        // Those that act at once do it on what is highlighted.
        if self.tools.stays(index)
            && let Some(selection) = self.document.as_mut().and_then(|d| d.selection.as_mut())
            && !selection.chosen
        {
            selection.level = 0;
        }
        self.update_highlight(false);
        let view = view_of(self.document.as_ref(), &self.elements);
        self.tools.update(&view);
        let event = self.tools.choose(index, &view);
        self.handle_tool_event(event);
    }

    fn handle_tool_event(&mut self, event: ToolEvent) {
        match event {
            ToolEvent::None => {}
            ToolEvent::Failed(reason) => self.status = Status::Error(reason),
            ToolEvent::Apply { change, revision } => self.apply_change(&change, revision),
        }
    }

    /// Changes the code as a tool asks, as one step for undo.
    fn apply_change(&mut self, change: &Change, revision: u64) {
        let Some(doc) = &mut self.document else {
            return;
        };
        let Some(editor) = &mut doc.editor else {
            return;
        };
        if editor.revision() != revision || !editor.is_editable() {
            self.tools.cancel();
            self.status = Status::Error("The code has changed in the meantime: try again".into());
            return;
        }
        let text = match apply_edits(editor.text(), &change.edits) {
            Ok(text) => text,
            Err(err) => {
                self.tools.cancel();
                self.status = Status::Error(format!("Nothing was changed: {err}"));
                return;
            }
        };
        let statement = change.follow.find(&text, &change.edits);
        editor.set_text(text);
        let revision = editor.revision();
        doc.followed = Some(Followed {
            revision,
            edits: change.edits.clone(),
            statement,
            moved: change.follow.moved(),
            done: change.done.clone(),
        });
        self.tools.applied(change, statement, revision);
        self.code_changed();
    }

    /// Undoes the last change of the code, or repeats the one undone last.
    fn undo_or_redo(&mut self, undo: bool) {
        let Some(editor) = self.document.as_mut().and_then(|d| d.editor.as_mut()) else {
            return;
        };
        let changed = if undo { editor.undo() } else { editor.redo() };
        if changed {
            self.tools.cancel();
            self.code_changed();
        }
    }

    /// Re-evaluates when a watched file changed on disk.
    fn watch_files(&mut self, ctx: &egui::Context) {
        if self.last_watch.elapsed() < WATCH_INTERVAL {
            return;
        }
        self.last_watch = Instant::now();
        let Some(doc) = &mut self.document else {
            return;
        };
        if doc.pending.is_some() || self.loading_mesh.is_some() {
            return;
        }
        // The edited file itself is the editor's business.
        let main = doc.editor.as_ref().map(|e| e.path().to_path_buf());
        let dependency_changed = doc
            .dependencies
            .iter()
            .filter(|(path, _)| Some(path) != main.as_ref())
            .any(|(path, seen)| modified_time(path) != *seen);
        let mut code_changed = false;
        if let Some(editor) = &mut doc.editor
            && editor.disk_changed()
        {
            if editor.is_dirty() {
                editor.set_conflict();
            } else {
                match editor.reload_from_disk() {
                    Ok(()) => code_changed = true,
                    Err(err) => {
                        // Deleted or locked: keep the code and say so.
                        editor.set_conflict();
                        self.status = Status::Error(format!("Cannot read the file: {err}"));
                    }
                }
            }
        }
        if code_changed {
            self.code_changed();
        } else if dependency_changed {
            self.reload(ctx);
        } else if let Some(cust) = &mut self.customizer {
            cust.refresh_presets_if_changed();
        }
    }

    // ------------------------------------------------------------- export

    /// Creates an empty `.scad` file and opens it.
    fn new_dialog(&mut self, ctx: &egui::Context) {
        let picked = rfd::FileDialog::new()
            .set_title("New model")
            .add_filter("OpenSCAD", &["scad"])
            .set_file_name("model.scad")
            .save_file();
        let Some(mut path) = picked else {
            return;
        };
        if !has_extension(&path, "scad") {
            path.as_mut_os_string().push(".scad");
        }
        // Never empties a file with something in it.
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > 0) {
            self.status = Status::Error(format!(
                "{} already exists: open it, or choose another name",
                file_name(&path)
            ));
            return;
        }
        match scad_customizer::write_file_atomic(&path, b"") {
            Ok(()) => self.request_open(path, ctx),
            Err(err) => {
                self.status = Status::Error(format!("Cannot create {}: {err}", file_name(&path)));
            }
        }
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        let picked = rfd::FileDialog::new()
            .set_title("Open model")
            .add_filter(
                "Models (OpenSCAD, STL, OFF, 3MF)",
                &["scad", "stl", "off", "3mf"],
            )
            .add_filter("OpenSCAD", &["scad"])
            .add_filter("STL", &["stl"])
            .add_filter("OFF", &["off"])
            .add_filter("3MF", &["3mf"])
            .pick_file();
        if let Some(path) = picked {
            self.request_open(path, ctx);
        }
    }

    fn export_dialog(&mut self, format: ExportFormat) {
        let Some(doc) = &self.document else {
            return;
        };
        let (label, ext) = match format {
            ExportFormat::Stl(_) => ("STL", "stl"),
            ExportFormat::ThreeMf => ("3MF", "3mf"),
        };
        let Some(solid) = &doc.solid else {
            self.status = Status::Error(if doc.is_planar {
                format!("Result is 2D: {label} requires a 3D object")
            } else {
                "Nothing to export".into()
            });
            return;
        };
        let stem = doc
            .path
            .file_stem()
            .map_or_else(|| "model".into(), |s| s.to_string_lossy().into_owned());
        let picked = rfd::FileDialog::new()
            .set_title(format!("Export {label}"))
            .add_filter(label, &[ext])
            .set_file_name(format!("{stem}.{ext}"))
            .save_file();
        let Some(path) = picked else {
            return;
        };
        let mut bytes = Vec::new();
        let encoded = match format {
            ExportFormat::Stl(stl) => mesh_io::write_stl(solid, &mut bytes, stl),
            ExportFormat::ThreeMf => {
                // Invalid colors (a channel outside 0..=1) are written black,
                // like OpenSCAD; the console already warned about them.
                let colors: Vec<Option<mesh_io::Rgb8>> = doc
                    .colors
                    .iter()
                    .map(|c| c.map(|rgba| mesh_io::rgb8(rgba).unwrap_or([0, 0, 0])))
                    .collect();
                let options = mesh_io::ThreeMfOptions {
                    title: doc
                        .path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned()),
                    creation_date: Some(mesh_io::threemf::creation_date(SystemTime::now())),
                    object_name: stem,
                    ..Default::default()
                };
                mesh_io::write_3mf(solid, &colors, &options, &mut bytes)
            }
        };
        // Written atomically: a failed export never leaves half a file.
        let written = encoded.and_then(|()| scad_customizer::write_file_atomic(&path, &bytes));
        self.status = match written {
            Ok(()) => Status::Info(format!("Exported {}", path.display())),
            Err(err) => Status::Error(format!("Export failed: {err}")),
        };
    }

    // ----------------------------------------------------------------- input

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .find(|p| has_extension(p, "scad") || is_mesh_file(p))
        });
        if let Some(path) = dropped {
            self.request_open(path, ctx);
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        // A question on the screen takes the keys (Esc, Delete…).
        if self.unsaved_prompt.is_some() || self.tools.is_asking() {
            return;
        }
        if ctx.input_mut(|i| i.consume_shortcut(&NEW)) {
            self.new_dialog(ctx);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&OPEN)) {
            self.open_dialog(ctx);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&SAVE)) {
            self.save();
        }
        // The longer shortcut first: Ctrl+E also matches Ctrl+Shift+E.
        if ctx.input_mut(|i| i.consume_shortcut(&EXPORT_3MF)) {
            self.export_dialog(ExportFormat::ThreeMf);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&EXPORT)) {
            self.export_dialog(ExportFormat::Stl(StlFormat::Binary));
        }
        if ctx.input_mut(|i| i.consume_shortcut(&RELOAD)) {
            self.reload(ctx);
        }
        // Other text fields keep their own undo; that of the code is ours.
        let editor = self.document.as_ref().and_then(|d| d.editor.as_ref());
        let for_code = ctx
            .memory(|m| m.focused())
            .is_none_or(|id| editor.is_some_and(|e| e.is_field(id)));
        if for_code {
            // The longer shortcut first, as above.
            if ctx.input_mut(|i| i.consume_shortcut(&REDO_SHIFT) || i.consume_shortcut(&REDO)) {
                self.undo_or_redo(false);
            }
            if ctx.input_mut(|i| i.consume_shortcut(&UNDO)) {
                self.undo_or_redo(true);
            }
        }
        let typing = ctx.egui_wants_keyboard_input();
        if !typing && ctx.input_mut(|i| i.consume_shortcut(&FIT)) {
            self.viewport.fit();
        }
        let has_selection = self
            .document
            .as_ref()
            .is_some_and(|d| d.selection.is_some())
            || self.elements.has_selection();
        if !typing
            && (has_selection || self.tools.is_active())
            && ctx.input_mut(|i| i.consume_shortcut(&CLEAR_SELECTION))
        {
            if self.tools.can_cancel() {
                self.tools.cancel_drag();
            } else if self.tools.back() {
                ctx.request_repaint();
            } else if has_selection {
                self.handle_selection_event(SelectionEvent::Clear);
            } else {
                self.tools.leave();
            }
        }
        if !typing && let Some(index) = self.tools.take_key(ctx) {
            self.choose_tool(index);
        }
        if !typing && let Some(mode) = self.elements.take_mode_key(ctx) {
            self.set_pick_mode(mode);
        }
    }

    // -------------------------------------------------------------------- UI

    /// The menus, the commands on the file, its name, and the panels to show.
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            if let Some(logo) = &self.logo {
                ui.image((logo.id(), egui::Vec2::splat(20.0)));
            }
            self.menus(ui);
            ui.separator();
            ui.spacing_mut().item_spacing.x = 2.0;
            let editor = self.document.as_ref().and_then(|d| d.editor.as_ref());
            let (can_undo, can_redo) =
                editor.map_or((false, false), |e| (e.can_undo(), e.can_redo()));
            let can_save = self.has_unsaved_code();
            let mut clicked =
                |icon: Icon, name: &str, shortcut: &KeyboardShortcut, enabled: bool| {
                    let name = format!("{name} ({})", ui.ctx().format_shortcut(shortcut));
                    ui.add_enabled_ui(enabled, |ui| look::icon_button(ui, icon, false, &name))
                        .inner
                        .clicked()
                };
            let new = clicked(Icon::New, "New", &NEW, true);
            let open = clicked(Icon::Open, "Open", &OPEN, true);
            let save = clicked(Icon::Save, "Save", &SAVE, can_save);
            let undo = clicked(Icon::Undo, "Undo", &UNDO, can_undo);
            let redo = clicked(Icon::Redo, "Redo", &REDO, can_redo);
            if new {
                self.new_dialog(ui.ctx());
            }
            if open {
                self.open_dialog(ui.ctx());
            }
            if save {
                self.save();
            }
            if undo || redo {
                self.undo_or_redo(undo);
            }
            ui.separator();
            let file = self.document.as_ref().map(|d| (d.path.as_path(), can_save));
            let layout = &mut self.settings.layout;
            if window_controls(ui, layout, file) {
                self.settings_open = !self.settings_open;
            }
        });
    }

    /// The commands that make and change the model, and the exports.
    fn ribbon(&mut self, ui: &mut egui::Ui) {
        const EXPORTS: usize = 2;
        let (buttons, groups) = self.tools.ribbon_size();
        // Each group has a line after it, with its space.
        let needed =
            |button: f32| (buttons + EXPORTS) as f32 * (button + 1.0) + (groups + 1) as f32 * 13.0;
        let compact = ui.available_width() < needed(look::RIBBON_BUTTON.x);
        let mut chosen = None;
        let mut export = None;
        egui::ScrollArea::horizontal()
            .id_salt("ribbon")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let view = view_of(self.document.as_ref(), &self.elements);
                    self.tools.update(&view);
                    chosen = self.tools.ribbon(ui, &view, compact);
                    let has_solid = self.document.as_ref().is_some_and(|d| d.solid.is_some());
                    look::ribbon_group(ui, "Export", compact, |ui| {
                        ui.add_enabled_ui(has_solid, |ui| {
                            ui.spacing_mut().item_spacing.x = 1.0;
                            if look::ribbon_button(ui, Icon::Export3mf, "3MF", false, compact)
                                .on_hover_text(
                                    "Export for a slicer: millimeters, with the colors \
                                     (Ctrl+Shift+E)",
                                )
                                .clicked()
                            {
                                export = Some(ExportFormat::ThreeMf);
                            }
                            if look::ribbon_button(ui, Icon::ExportStl, "STL", false, compact)
                                .on_hover_text("Export a binary STL (Ctrl+E)")
                                .clicked()
                            {
                                export = Some(ExportFormat::Stl(StlFormat::Binary));
                            }
                        });
                    });
                });
            });
        if let Some(index) = chosen {
            self.choose_tool(index);
        }
        if let Some(format) = export {
            self.export_dialog(format);
        }
    }

    fn menus(&mut self, ui: &mut egui::Ui) {
        {
            ui.menu_button("File", |ui| {
                let shortcut = ui.ctx().format_shortcut(&NEW);
                if ui
                    .add(egui::Button::new("New…").shortcut_text(shortcut))
                    .on_hover_text("Create an empty .scad file")
                    .clicked()
                {
                    self.new_dialog(ui.ctx());
                }
                let shortcut = ui.ctx().format_shortcut(&OPEN);
                if ui
                    .add(egui::Button::new("Open…").shortcut_text(shortcut))
                    .clicked()
                {
                    self.open_dialog(ui.ctx());
                }
                let shortcut = ui.ctx().format_shortcut(&RELOAD);
                if ui
                    .add_enabled(
                        self.document.is_some(),
                        egui::Button::new("Reload").shortcut_text(shortcut),
                    )
                    .clicked()
                {
                    self.reload(ui.ctx());
                }
                let shortcut = ui.ctx().format_shortcut(&SAVE);
                let can_save = self.has_unsaved_code();
                if ui
                    .add_enabled(can_save, egui::Button::new("Save").shortcut_text(shortcut))
                    .clicked()
                {
                    self.save();
                }
                ui.separator();
                let has_solid = self.document.as_ref().is_some_and(|d| d.solid.is_some());
                let shortcut = ui.ctx().format_shortcut(&EXPORT_3MF);
                if ui
                    .add_enabled(
                        has_solid,
                        egui::Button::new("Export 3MF…").shortcut_text(shortcut),
                    )
                    .on_hover_text("For slicers: millimeters, with the colors of color()")
                    .clicked()
                {
                    self.export_dialog(ExportFormat::ThreeMf);
                }
                let shortcut = ui.ctx().format_shortcut(&EXPORT);
                if ui
                    .add_enabled(
                        has_solid,
                        egui::Button::new("Export STL (binary)…").shortcut_text(shortcut),
                    )
                    .clicked()
                {
                    self.export_dialog(ExportFormat::Stl(StlFormat::Binary));
                }
                if ui
                    .add_enabled(has_solid, egui::Button::new("Export STL (ASCII)…"))
                    .clicked()
                {
                    self.export_dialog(ExportFormat::Stl(StlFormat::Ascii));
                }
                ui.separator();
                if ui.button("Settings…").clicked() {
                    self.settings_open = true;
                }
                ui.separator();
                if ui.button("Quit").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });

            ui.menu_button("Edit", |ui| {
                let editor = self.document.as_ref().and_then(|d| d.editor.as_ref());
                let can_undo = editor.is_some_and(Editor::can_undo);
                let can_redo = editor.is_some_and(Editor::can_redo);
                for (undo, label, enabled, shortcut) in [
                    (true, "Undo", can_undo, &UNDO),
                    (false, "Redo", can_redo, &REDO),
                ] {
                    let shortcut = ui.ctx().format_shortcut(shortcut);
                    if ui
                        .add_enabled(enabled, egui::Button::new(label).shortcut_text(shortcut))
                        .clicked()
                    {
                        self.undo_or_redo(undo);
                    }
                }
            });

            ui.menu_button("View", |ui| {
                let shortcut = ui.ctx().format_shortcut(&FIT);
                if ui
                    .add(egui::Button::new("Fit to view").shortcut_text(shortcut))
                    .clicked()
                {
                    self.viewport.fit();
                }
                ui.separator();
                for preset in ViewPreset::ALL {
                    if ui.button(preset.label()).clicked() {
                        self.viewport.set_view(preset);
                    }
                }
                ui.separator();
                let mut projection = self.viewport.projection();
                ui.radio_value(&mut projection, Projection::Perspective, "Perspective");
                ui.radio_value(&mut projection, Projection::Orthographic, "Orthographic");
                if projection != self.viewport.projection() {
                    self.viewport.set_projection(projection);
                }
                ui.separator();
                let mut style = self.viewport.style();
                ui.checkbox(&mut style.show_grid, "Grid");
                ui.checkbox(&mut style.show_axes, "Axes");
                ui.checkbox(&mut style.show_edges, "Edges");
                if style != self.viewport.style() {
                    self.viewport.set_style(style);
                }
                ui.separator();
                let layout = &mut self.settings.layout;
                ui.checkbox(&mut layout.left, "Model and code");
                ui.checkbox(&mut layout.right, "Properties and parameters");
                ui.checkbox(&mut layout.console, "Console");
            });

            ui.menu_button("Help", |ui| {
                if let Some(release) = self.update.available_release().cloned() {
                    if self.update.install_mode() == InstallMode::Installed
                        && release.setup_asset.is_some()
                    {
                        if ui
                            .add_enabled(
                                !self.update.is_downloading(),
                                egui::Button::new(format!("Update to v{}…", release.version)),
                            )
                            .clicked()
                        {
                            self.update.start_download(ui.ctx());
                        }
                    } else if ui
                        .button(format!("Open release v{}…", release.version))
                        .clicked()
                    {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(&release.html_url));
                    }
                    ui.separator();
                }
                let can_check = !self.update.is_checking() && !self.update.is_downloading();
                if ui
                    .add_enabled(can_check, egui::Button::new("Check for updates…"))
                    .clicked()
                {
                    self.update.start_manual_check(ui.ctx());
                    self.status = Status::Info("Checking for updates…".into());
                }
                if ui.button("Mouse and keyboard").clicked() {
                    self.mouse_help_open = true;
                }
                ui.separator();
                if ui.button(format!("About {}", crate::APP_NAME)).clicked() {
                    self.about_open = true;
                }
            });
        }
    }

    fn customizer_panel(&mut self, ui: &mut egui::Ui) {
        let Some(cust) = &mut self.customizer else {
            return;
        };
        let event = cust.ui(ui);
        self.handle_customizer_event(event);
    }

    fn handle_customizer_event(&mut self, event: CustomizerEvent) {
        match event {
            CustomizerEvent::None => {}
            CustomizerEvent::Evaluate => self.evaluate(),
            CustomizerEvent::ApplyRequested => {
                let event = match (
                    &mut self.customizer,
                    self.document.as_ref().and_then(|d| d.editor.as_ref()),
                ) {
                    (Some(cust), Some(editor)) if editor.is_editable() => {
                        cust.apply_to_source(editor.text())
                    }
                    _ => CustomizerEvent::Status {
                        is_error: true,
                        message: "This file cannot be edited".into(),
                    },
                };
                self.handle_customizer_event(event);
            }
            CustomizerEvent::Applied { count, text } => {
                let Some(editor) = self.document.as_mut().and_then(|d| d.editor.as_mut()) else {
                    return;
                };
                // Saved right away, as before the editor existed, unless the
                // code has other unsaved edits: those are the user's to save.
                let had_edits = editor.is_dirty();
                editor.set_text(text);
                let name = file_name(editor.path());
                self.status = if had_edits {
                    Status::Info(format!(
                        "Applied {count} parameter(s) to the code of {name} (not saved yet)"
                    ))
                } else {
                    match editor.save() {
                        Ok(()) => Status::Info(format!("Applied {count} parameter(s) to {name}")),
                        Err(err) => Status::Error(format!("Cannot save {name}: {err}")),
                    }
                };
                // A change still inside the debounce window was not rendered
                // yet: render the code as it is now.
                self.evaluate();
            }
            CustomizerEvent::Status { is_error, message } => {
                self.status = if is_error {
                    Status::Error(message)
                } else {
                    Status::Info(message)
                };
            }
        }
    }

    /// The tabs of a side, given that the code and the parameters exist.
    fn tabs_of(&self, side: PanelSide) -> Vec<(Tab, Icon, &'static str)> {
        let mut tabs = match side {
            PanelSide::Left => vec![
                (Tab::Model, Icon::Tree, "Model"),
                (Tab::Code, Icon::Code, "Code"),
            ],
            PanelSide::Right => vec![(Tab::Properties, Icon::Ruler, "Properties")],
        };
        if self.customizer.is_some() && self.settings.customizer_side == side {
            tabs.push((Tab::Parameters, Icon::Parameters, "Parameters"));
        }
        tabs
    }

    /// One of the panels at the sides of the 3D view.
    fn side_panel(&mut self, ui: &mut egui::Ui, side: PanelSide) {
        let tabs = self.tabs_of(side);
        let layout = &mut self.settings.layout;
        let current = match side {
            PanelSide::Left => &mut layout.left_tab,
            PanelSide::Right => &mut layout.right_tab,
        };
        if !tabs.iter().any(|(tab, ..)| tab == current) {
            *current = tabs[0].0;
        }
        look::tabs(ui, current, &tabs);
        match *current {
            Tab::Model => self.tree_panel(ui),
            Tab::Code => self.editor_panel(ui),
            Tab::Parameters => self.customizer_panel(ui),
            Tab::Properties => {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.properties_panel(ui));
            }
        }
    }

    fn tree_panel(&mut self, ui: &mut egui::Ui) {
        let Some((doc, editor)) = self
            .document
            .as_ref()
            .and_then(|d| Some((d, d.editor.as_ref()?)))
        else {
            return;
        };
        // Of the same code as the rows.
        if doc.pending.is_none()
            && !doc.failed
            && doc.evaluated_revision == editor.revision()
            && let Some(provenance) = &doc.provenance
        {
            self.tree.update(editor.text(), editor.revision());
            self.tree.evaluated(doc.generation, provenance, &doc.path);
        }
        let clicked = self
            .tree
            .ui(ui, editor.text(), editor.revision(), doc.selection.as_ref());
        if let Some(targets) = clicked {
            let extend = ui.input(|i| i.modifiers.shift);
            self.select_row(&targets, extend);
        }
    }

    fn properties_panel(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.document else {
            ui.weak("No model loaded.");
            return;
        };
        let mut event = SelectionEvent::None;
        if self.elements.mode() != PickMode::Code {
            if doc.solid.is_some() {
                // With a tool, Shift chooses what the tool works on.
                let most = if self.tools.is_active() { 1 } else { 2 };
                if self.elements.panel_ui(ui, doc.selection.as_ref(), most) {
                    event = SelectionEvent::Clear;
                }
                ui.add_space(10.0);
                ui.separator();
            }
        } else if doc.kind == DocumentKind::Scad && doc.model().is_some() {
            event = selection::selection_ui(ui, doc.selection.as_ref());
            ui.add_space(10.0);
            ui.separator();
        }

        ui.horizontal(|ui| look::title(ui, Icon::Box, "Model"));
        egui::Grid::new("model_info")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                if let Some(stats) = &doc.stats {
                    let size = stats.bounds.size();
                    let size = format!("{:.2} × {:.2} × {:.2} mm", size.x, size.y, size.z);
                    info_row(ui, "Size", size);
                    if let Some(volume) = stats.volume {
                        info_row(ui, "Volume", format!("{volume:.2} mm³"));
                    }
                    info_row(ui, "Surface", format!("{:.2} mm²", stats.area));
                    info_row(ui, "Min", format_point(stats.bounds.min));
                    info_row(ui, "Max", format_point(stats.bounds.max));
                    info_row(ui, "Type", if doc.is_planar { "2D" } else { "3D" });
                    info_row(ui, "Triangles", stats.triangles.to_string());
                    info_row(ui, "Vertices", stats.vertices.to_string());
                }
                if let Some((eval, mesh)) = doc.timings {
                    info_row(ui, "Evaluation", format!("{} ms", eval.as_millis()));
                    info_row(ui, "Geometry", format!("{} ms", mesh.as_millis()));
                }
            });
        self.handle_selection_event(event);
    }

    // ------------------------------------------------------ on the 3D view

    /// What clicks select, and how the model is shown. Returns the newly
    /// chosen selection mode.
    fn view_bar(&mut self, ctx: &egui::Context, rect: egui::Rect) -> Option<PickMode> {
        egui::Area::new(egui::Id::unique("view_bar"))
            .pivot(egui::Align2::CENTER_TOP)
            .fixed_pos(rect.center_top() + egui::vec2(0.0, GAP))
            .constrain_to(rect)
            .show(ctx, |ui| {
                look::card(ui)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            let mode = self.elements.mode_ui(ui);
                            ui.separator();
                            if look::icon_button(ui, Icon::Fit, false, "Fit to view (F)").clicked()
                            {
                                self.viewport.fit();
                            }
                            let (icon, other, name) = match self.viewport.projection() {
                                Projection::Perspective => (
                                    Icon::Perspective,
                                    Projection::Orthographic,
                                    "Perspective: click for orthographic",
                                ),
                                Projection::Orthographic => (
                                    Icon::Orthographic,
                                    Projection::Perspective,
                                    "Orthographic: click for perspective",
                                ),
                            };
                            if look::icon_button(ui, icon, false, name).clicked() {
                                self.viewport.set_projection(other);
                            }
                            ui.separator();
                            let mut style = self.viewport.style();
                            for (icon, name, shown) in [
                                (Icon::Grid, "Grid", &mut style.show_grid),
                                (Icon::Axes, "Axes", &mut style.show_axes),
                                (Icon::Edges, "Edges", &mut style.show_edges),
                            ] {
                                if look::icon_button(ui, icon, *shown, name).clicked() {
                                    *shown = !*shown;
                                }
                            }
                            if style != self.viewport.style() {
                                self.viewport.set_style(style);
                            }
                            mode
                        })
                        .inner
                    })
                    .inner
            })
            .inner
    }

    fn view_cube(&mut self, ctx: &egui::Context, rect: egui::Rect) {
        let card = if self.tools.is_active() {
            CARD_WIDTH + 2.0 * GAP
        } else {
            0.0
        };
        if rect.width() < card + CUBE + 3.0 * GAP || rect.height() < BAR + CUBE + GAP {
            return;
        }
        // Beside the bar, or under it when there is no room.
        let top = if rect.width() < 560.0 { BAR } else { GAP };
        egui::Area::new(egui::Id::unique("view_cube"))
            .fixed_pos(rect.right_top() + egui::vec2(-CUBE - GAP, top))
            .show(ctx, |ui| self.viewport.view_cube(ui, CUBE));
    }

    /// The settings of the tool in use, on the left of the 3D view.
    fn tool_card(&mut self, ctx: &egui::Context, rect: egui::Rect) -> ToolEvent {
        if !self.tools.is_active() {
            return ToolEvent::None;
        }
        let view = view_of(self.document.as_ref(), &self.elements);
        self.tools.update(&view);
        egui::Area::new(egui::Id::unique("tool_card"))
            .fixed_pos(rect.left_top() + egui::vec2(GAP, BAR))
            .show(ctx, |ui| {
                look::card(ui)
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.set_width(CARD_WIDTH.min(rect.width() - 40.0));
                        // An area offers the height it had before: the settings
                        // of a longer tool would stay cut.
                        let most = (rect.height() - BAR - 36.0).max(60.0);
                        ui.set_max_height(most);
                        egui::ScrollArea::vertical()
                            .max_height(most)
                            .auto_shrink([false, true])
                            .show(ui, |ui| self.tools.panel(ui, &view))
                            .inner
                    })
                    .inner
            })
            .inner
    }

    /// What to do first, while no file is open.
    fn welcome(&mut self, ctx: &egui::Context, rect: egui::Rect) {
        egui::Area::new(egui::Id::unique("welcome"))
            .pivot(egui::Align2::CENTER_CENTER)
            .fixed_pos(rect.center())
            .constrain_to(rect)
            .show(ctx, |ui| {
                look::card(ui).inner_margin(24).show(ui, |ui| {
                    ui.set_width(260.0);
                    ui.vertical_centered(|ui| {
                        if let Some(logo) = &self.logo {
                            ui.image((logo.id(), egui::Vec2::splat(72.0)));
                        }
                        ui.add_space(4.0);
                        ui.heading(crate::APP_NAME);
                        ui.add_space(12.0);
                        if look::action(ui, true, "New model").clicked() {
                            self.new_dialog(ctx);
                        }
                        let size = egui::vec2(ui.available_width(), 26.0);
                        let open = egui::Button::new((
                            egui::Atom::grow(),
                            "Open a file…",
                            egui::Atom::grow(),
                        ))
                        .min_size(size);
                        if ui.add(open).clicked() {
                            self.open_dialog(ctx);
                        }
                        ui.add_space(8.0);
                        ui.weak("Or drop a .scad, .stl, .off or .3mf file here.");
                    });
                });
            });
    }

    fn mouse_help(&mut self, ctx: &egui::Context) {
        egui::Window::new("Mouse and keyboard")
            .open(&mut self.mouse_help_open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                egui::Grid::new("mouse_help")
                    .num_columns(2)
                    .spacing([20.0, 6.0])
                    .show(ui, |ui| {
                        for (keys, what) in [
                            ("Left button", "Turn the view"),
                            ("Right or middle button, Shift+left", "Move the view"),
                            ("Wheel", "Zoom"),
                            ("Double click, F", "Fit to view"),
                            ("View cube", "Look from a side, an edge or a corner"),
                            ("Click", "Select"),
                            ("Shift+click", "Select a second one"),
                            ("1, 2, 3", "Select objects, faces, edges"),
                            ("K, G, E", "Sketch, edit drawing, extrude"),
                            ("P", "Push or pull a face"),
                            ("M, R, S, D", "Move, rotate, scale, duplicate"),
                            ("Delete", "Delete the object"),
                            ("Esc", "One step back, or clear the selection"),
                            ("F5", "Compute the model again"),
                        ] {
                            ui.strong(keys);
                            ui.label(what);
                            ui.end_row();
                        }
                    });
            });
    }

    fn console_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            look::title(ui, Icon::Console, "Console");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if look::small_icon_button(ui, Icon::Close, "Close the console").clicked() {
                    self.settings.layout.console = false;
                }
                if look::small_icon_button(ui, Icon::Trash, "Clear the messages").clicked() {
                    self.console.clear();
                }
            });
        });
        ui.separator();
        let visuals = ui.visuals().clone();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                if self.console.is_empty() {
                    ui.weak("No messages.");
                }
                for line in &self.console {
                    let color = match line.kind {
                        LineKind::Echo => visuals.text_color(),
                        LineKind::Warning => visuals.warn_fg_color,
                        LineKind::Error => visuals.error_fg_color,
                        LineKind::Trace => visuals.weak_text_color(),
                    };
                    ui.add(
                        egui::Label::new(egui::RichText::new(&line.text).monospace().color(color))
                            .wrap(),
                    );
                }
            });
    }

    fn editor_panel(&mut self, ui: &mut egui::Ui) {
        let Some(editor) = self.document.as_mut().and_then(|d| d.editor.as_mut()) else {
            return;
        };
        let event = editor.ui(ui);
        let cursor = editor.take_cursor_move();
        match event {
            // Typing is evaluated once it pauses (see `take_due_change`).
            EditorEvent::None | EditorEvent::Changed => {}
            EditorEvent::Save => self.save(),
            EditorEvent::Reloaded => self.code_changed(),
        }
        if let Some(offset) = cursor {
            self.select_at_cursor(offset);
        }
    }

    /// The cursor moved in the editor: select the code under it on the
    /// model, like a click on the model selects its code.
    fn select_at_cursor(&mut self, offset: usize) {
        // The panel shows the code of the selected face or edge instead.
        if self.elements.mode() != PickMode::Code {
            return;
        }
        let Some(doc) = &mut self.document else {
            return;
        };
        let (Some(editor), Some(provenance)) = (&doc.editor, &doc.provenance) else {
            return;
        };
        // Offsets of an edited, not yet evaluated text mean nothing.
        if doc.evaluated_revision != editor.revision() {
            return;
        }
        // Inside the selected code (e.g. a level chosen in the model panel,
        // or the code a click revealed): keep the selection as it is.
        let inside = doc.selection.as_ref().is_some_and(|s| {
            let link = s.current();
            link.location.path == doc.path
                && (link.source.start as usize..=link.source.end as usize).contains(&offset)
        });
        if inside {
            return;
        }
        let selection = provenance.select_at(&doc.path, offset);
        if selection.is_none() && doc.selection.is_none() {
            return;
        }
        doc.selection = selection;
        doc.second = None;
        doc.followed = None;
        self.update_highlight(false);
    }

    /// Asks whether to save the code before opening another file or quitting.
    fn unsaved_prompt(&mut self, ctx: &egui::Context) {
        let Some(after) = self.unsaved_prompt.clone() else {
            return;
        };
        let name = self
            .document
            .as_ref()
            .map_or_else(String::new, |d| file_name(&d.path));
        let mut choice = None;
        let mut cancel = false;
        egui::Modal::new(egui::Id::unique("unsaved_changes")).show(ctx, |ui| {
            ui.heading("Unsaved changes");
            ui.add_space(4.0);
            ui.label(format!("Save the changes to {name}?"));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    choice = Some(true);
                }
                if ui.button("Don't save").clicked() {
                    choice = Some(false);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    cancel = true;
                }
            });
        });
        if cancel {
            self.unsaved_prompt = None;
            if let AfterUnsaved::InstallUpdate { temp_dir, .. } = after {
                update::cleanup_temp_dir(&temp_dir);
            }
            return;
        }
        let Some(save) = choice else {
            return;
        };
        self.unsaved_prompt = None;
        if save {
            self.save();
            if self.has_unsaved_code() {
                // Saving failed: the status bar says why.
                if let AfterUnsaved::InstallUpdate { temp_dir, .. } = after {
                    update::cleanup_temp_dir(&temp_dir);
                }
                return;
            }
        }
        match after {
            AfterUnsaved::Open(path) => self.open(path, ctx),
            AfterUnsaved::Quit => {
                self.close_confirmed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            AfterUnsaved::InstallUpdate {
                installer_path,
                temp_dir,
            } => {
                self.launch_installer_and_quit(&installer_path, &temp_dir, ctx);
            }
        }
    }

    fn poll_update(&mut self, ctx: &egui::Context) {
        match self.update.poll() {
            UpdateEvent::None => {}
            UpdateEvent::StatusInfo(msg) => self.status = Status::Info(msg),
            UpdateEvent::StatusError(msg) => self.status = Status::Error(msg),
            UpdateEvent::ReadyToInstall {
                installer_path,
                temp_dir,
            } => {
                if self.has_unsaved_code() {
                    self.unsaved_prompt = Some(AfterUnsaved::InstallUpdate {
                        installer_path,
                        temp_dir,
                    });
                } else {
                    self.launch_installer_and_quit(&installer_path, &temp_dir, ctx);
                }
            }
        }
    }

    fn launch_installer_and_quit(
        &mut self,
        installer_path: &Path,
        temp_dir: &Path,
        ctx: &egui::Context,
    ) {
        match update::spawn_silent_installer(installer_path) {
            Ok(()) => {
                self.close_confirmed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(err) => {
                update::cleanup_temp_dir(temp_dir);
                self.status = Status::Error(format!("Cannot start update installer: {err}"));
            }
        }
    }

    fn update_notice_banner(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(release) = self.update.notice_release().cloned() else {
            return;
        };
        ui.horizontal(|ui| {
            ui.label(format!(
                "A new version (v{}) is available.",
                release.version
            ));
            if self.update.install_mode() == InstallMode::Installed && release.setup_asset.is_some()
            {
                if ui
                    .button(format!("Update to v{}", release.version))
                    .clicked()
                {
                    self.update.start_download(ctx);
                }
                if ui.button("Release notes").clicked() {
                    ctx.open_url(egui::OpenUrl::new_tab(&release.html_url));
                }
            } else if ui.button("Open release page").clicked() {
                ctx.open_url(egui::OpenUrl::new_tab(&release.html_url));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Dismiss").clicked() {
                    self.update.dismiss_notice();
                }
            });
        });
    }

    fn about_window(&mut self, ctx: &egui::Context) {
        let mut open = self.about_open;
        egui::Window::new(format!("About {}", crate::APP_NAME))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(360.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some(logo) = &self.logo {
                        ui.image((logo.id(), egui::Vec2::splat(48.0)));
                    }
                    ui.heading(format!("{} v{}", crate::APP_NAME, crate::APP_VERSION));
                });
                ui.add_space(4.0);
                ui.label(env!("CARGO_PKG_DESCRIPTION"));
                ui.add_space(8.0);
                ui.label("License: GPL-3.0-or-later");
                ui.hyperlink_to(update::repository_url(), update::repository_url());
                ui.add_space(8.0);
                ui.weak(format!("Graphics: {}", self.gpu_name));
            });
        self.about_open = open;
    }

    /// Closing the window with unsaved code asks first.
    fn guard_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested())
            && !self.close_confirmed
            && self.has_unsaved_code()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.unsaved_prompt = Some(AfterUnsaved::Quit);
        }
    }

    /// Shows or hides the console; says how many problems are in it.
    fn console_button(&mut self, ui: &mut egui::Ui) {
        let count = |kind: LineKind| self.console.iter().filter(|l| l.kind == kind).count();
        let (errors, warnings) = (count(LineKind::Error), count(LineKind::Warning));
        let plural = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
        let (icon, name) = if errors > 0 {
            (Icon::Error, plural(errors, "error"))
        } else if warnings > 0 {
            (Icon::Warning, plural(warnings, "warning"))
        } else {
            (Icon::Console, "Console".to_owned())
        };
        let shown = &mut self.settings.layout.console;
        ui.scope(|ui| {
            if look::button(ui, icon, &name, *shown)
                .on_hover_text("Show or hide the messages of the model")
                .clicked()
            {
                *shown = !*shown;
            }
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let downloading = self.update.download_status_text();
            let busy = downloading.is_some()
                || self.update.is_checking()
                || self.loading_mesh.is_some()
                || self.document.as_ref().is_some_and(|d| d.pending.is_some());
            if busy {
                ui.spinner();
            }
            // From the right, so that a long message leaves room for the rest.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.console_button(ui);
                if let Some(stats) = self.document.as_ref().and_then(|d| d.stats.as_ref()) {
                    let size = stats.bounds.size();
                    ui.weak(format!("{:.1} × {:.1} × {:.1} mm", size.x, size.y, size.z))
                        .on_hover_text("Size of the model");
                    ui.separator();
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if let Some(text) = downloading {
                        ui.label(text);
                        if ui.small_button("Cancel").clicked() {
                            self.update.cancel_download();
                        }
                        return;
                    }
                    let text = match &self.status {
                        Status::Info(text) => egui::RichText::new(text),
                        Status::Error(text) => {
                            egui::RichText::new(text).color(ui.visuals().error_fg_color)
                        }
                    };
                    ui.add(egui::Label::new(text).truncate());
                });
            });
        });
    }
}

/// The icon of the app, to be shown in the window.
fn load_logo(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let icon = eframe::icon_data::from_png_bytes(crate::ICON).ok()?;
    let size = [icon.width as usize, icon.height as usize];
    let image = egui::ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
    let options = egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));
    Some(ctx.load_texture("logo", image, options))
}

/// A name and a value in a grid of two columns. A long value goes on another
/// line instead of making the panel wider than it is.
pub fn info_row(
    ui: &mut egui::Ui,
    name: &str,
    value: impl Into<egui::WidgetText>,
) -> egui::Response {
    ui.label(name);
    let response = ui.add(egui::Label::new(value).wrap());
    ui.end_row();
    response
}

/// The rest of the top bar: the name of the file, with whether it has unsaved
/// changes, and at the right end the panels to show. Returns whether the
/// button of the settings was clicked.
fn window_controls(ui: &mut egui::Ui, layout: &mut Layout, file: Option<(&Path, bool)>) -> bool {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let settings = look::icon_button(ui, Icon::Settings, false, "Settings").clicked();
        for (icon, name, shown) in [
            (
                Icon::PanelRight,
                "Properties and parameters",
                &mut layout.right,
            ),
            (Icon::Console, "Console", &mut layout.console),
            (Icon::PanelLeft, "Model and code", &mut layout.left),
        ] {
            if look::icon_button(ui, icon, *shown, name).clicked() {
                *shown = !*shown;
            }
        }
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let Some((path, unsaved)) = file else {
                return;
            };
            let mut name = file_name(path);
            let mut hint = path.display().to_string();
            if unsaved {
                name.push_str(" ●");
                hint.push_str("\nUnsaved changes");
            }
            ui.add_space(6.0);
            let name = egui::RichText::new(name).strong();
            ui.add(egui::Label::new(name).truncate())
                .on_hover_text(hint);
        });
        settings
    })
    .inner
}

/// The width a side panel can have, so that the 3D view and the panels that
/// come after it (`others` at least) still have room in a narrow window.
fn most_width(ui: &egui::Ui, min: f32, others: f32) -> f32 {
    (ui.available_width() - VIEW_MIN - others).max(min)
}

/// `color()` per triangle (from [`RenderOutput::triangle_colors`]) for the
/// viewport: uncolored triangles, and invalid colors (-1, from an unparsable
/// name), get a negative opacity, i.e. the default color; the renderer clamps
/// the rest. Empty when nothing is colored.
pub fn viewport_colors(colors: &[Option<[f64; 4]>]) -> Vec<[f32; 4]> {
    colors
        .iter()
        .map(|c| c.map_or([0.0, 0.0, 0.0, -1.0], |c| c.map(|x| x as f32)))
        .collect()
}

/// Meshes to display for a render: the model (with its per-triangle
/// `colors`, empty when uncolored), then `#` and `%` subtrees.
pub fn layers_of<'a>(output: &'a RenderOutput, colors: &'a [[f32; 4]]) -> Vec<LayerMesh<'a>> {
    fn mesh_of(shape: &Shape) -> Option<&Mesh> {
        match shape {
            Shape::Solid(mesh) => Some(mesh),
            Shape::Planar { fill, .. } => Some(fill),
            Shape::Empty => None,
        }
    }
    let mut layers = Vec::new();
    if let Some(mesh) = mesh_of(&output.shape) {
        layers.push(LayerMesh {
            kind: LayerKind::Model,
            mesh,
            colors: (!colors.is_empty()).then_some(colors),
        });
    }
    for (shapes, kind) in [
        (&output.highlighted, LayerKind::Highlight),
        (&output.background, LayerKind::Background),
    ] {
        layers.extend(shapes.iter().filter_map(mesh_of).map(|mesh| LayerMesh {
            kind,
            mesh,
            colors: None,
        }));
    }
    layers
}

impl eframe::App for ViewerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_mesh_loading();
        self.poll_worker();
        self.poll_update(&ctx);
        self.watch_files(&ctx);
        self.handle_dropped_files(&ctx);
        self.handle_shortcuts(&ctx);
        self.guard_close(&ctx);

        if self
            .customizer
            .as_mut()
            .is_some_and(CustomizerState::take_due_evaluation)
        {
            self.evaluate();
        }
        let typed = self
            .document
            .as_mut()
            .and_then(|d| d.editor.as_mut())
            .is_some_and(|e| e.take_due_change(editor::TYPING_DELAY));
        if typed && self.settings.live_preview {
            self.code_changed();
        }

        // With vsync on, this presents exactly once per monitor refresh.
        if self.settings.frame_rate == FrameRate::Constant {
            ctx.request_repaint();
        } else {
            let mut next_wake = self.document.is_some().then_some(WATCH_INTERVAL);
            let pending = [
                self.customizer
                    .as_ref()
                    .and_then(CustomizerState::pending_repaint_delay),
                self.document
                    .as_ref()
                    .and_then(|d| d.editor.as_ref())
                    .and_then(|e| e.pending_delay(editor::TYPING_DELAY)),
            ];
            for delay in pending.into_iter().flatten() {
                next_wake = Some(next_wake.map_or(delay, |w| w.min(delay)));
            }
            if let Some(delay) = next_wake {
                ctx.request_repaint_after(delay);
            }
        }

        ctx.set_theme(self.settings.colors.preference());
        let mut open = self.settings_open;
        egui::Window::new("Settings")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .show(&ctx, |ui| {
                settings::settings_ui(ui, &mut self.settings);
            });
        self.settings_open = open;
        self.about_window(&ctx);
        self.mouse_help(&ctx);
        self.unsaved_prompt(&ctx);

        let bar = look::bar(ui);
        egui::Panel::top("menu")
            .frame(bar)
            .show_separator_line(false)
            .show(ui, |ui| self.top_bar(ui));
        egui::Panel::top("ribbon")
            .frame(bar)
            .show(ui, |ui| self.ribbon(ui));
        if self.update.notice_release().is_some() {
            egui::Panel::top("update_notice").show(ui, |ui| self.update_notice_banner(ui, &ctx));
        }
        egui::Panel::bottom("status")
            .frame(bar)
            .show(ui, |ui| self.status_bar(ui));
        if self.settings.layout.console {
            egui::Panel::bottom("console")
                .resizable(true)
                .default_size(170.0)
                .min_size(60.0)
                .show(ui, |ui| self.console_panel(ui));
        }
        let has_right = self.settings.layout.right && self.document.is_some();
        let has_code = self.document.as_ref().is_some_and(|d| d.editor.is_some());
        if self.settings.layout.left && has_code {
            let most = most_width(ui, LEFT_MIN, if has_right { RIGHT_MIN } else { 0.0 });
            // The code needs more room than the tree: each has its own width.
            let (id, width) = match self.settings.layout.left_tab {
                Tab::Code => ("code", 480.0),
                Tab::Parameters => ("parameters", 320.0),
                _ => ("tree", 270.0),
            };
            egui::Panel::left(id)
                .resizable(true)
                .default_size(width)
                .size_range(LEFT_MIN..=most)
                .show(ui, |ui| self.side_panel(ui, PanelSide::Left));
        }
        if has_right {
            let most = most_width(ui, RIGHT_MIN, 0.0);
            egui::Panel::right("properties")
                .resizable(true)
                .default_size(300.0)
                .size_range(RIGHT_MIN..=most)
                .show(ui, |ui| self.side_panel(ui, PanelSide::Right));
        }

        let render_state = self.render_state.clone();
        let view = view_of(self.document.as_ref(), &self.elements);
        self.tools.update(&view);
        let (response, dragged) = egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let mut response = self.viewport.ui(ui, &render_state);
                self.tools
                    .draw_ui(ui, &mut self.viewport, &mut response, &view);
                let event = self.tools.handles_ui(ui, &self.viewport, &view);
                (response, event)
            })
            .inner;
        let rect = self.viewport.rect();
        let typed = self.tool_card(&ctx, rect);
        let confirmed = self.tools.confirm(&ctx);
        self.handle_viewport(response, &ctx);
        self.handle_tool_event(dragged);
        self.handle_tool_event(typed);
        self.handle_tool_event(confirmed);
        if let Some(mode) = self.view_bar(&ctx, rect) {
            self.set_pick_mode(mode);
        }
        self.view_cube(&ctx, rect);
        if self.document.is_none() && self.loading_mesh.is_none() {
            self.welcome(&ctx, rect);
        }

        let view = view_of(self.document.as_ref(), &self.elements);
        self.tools.update(&view);
        let device = &render_state.device;
        if self
            .tools
            .show_preview(&mut self.viewport, device, &view, &ctx)
        {
            self.elements.restore_highlight();
            self.update_highlight(false);
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if let Some(cust) = &self.customizer {
            cust.persist_into(&mut self.persisted_customizer);
        }
        eframe::set_value(storage, settings::STORAGE_KEY, &self.settings);
        eframe::set_value(storage, customizer::STORAGE_KEY, &self.persisted_customizer);
        eframe::set_value(storage, update::STORAGE_KEY, self.update.persistence());
    }
}

/// The document as the modeling tools need it, or why they cannot change it.
fn view_of<'a>(document: Option<&'a Document>, elements: &'a Elements) -> ViewResult<'a> {
    let reason = |text: &str| Err(Blocked::Reason(text.into()));
    let Some(doc) = document else {
        return reason("Create a file first (File → New), or open one.");
    };
    let Some(editor) = &doc.editor else {
        return reason("Mesh files have no code to change.");
    };
    if !editor.is_editable() {
        return reason("This file cannot be edited.");
    }
    // The faces or edges are found again a moment after the new model.
    if doc.pending.is_some() || elements.is_recovering() {
        return Err(Blocked::Busy);
    }
    if doc.evaluated_revision != editor.revision() {
        // While typing the evaluation is about to start.
        return if editor.pending_delay(editor::TYPING_DELAY).is_some() {
            Err(Blocked::Busy)
        } else {
            reason("The code has changed since the model was made: press F5.")
        };
    }
    if doc.failed {
        return reason("The code has errors: see the console.");
    }
    Ok(View {
        path: &doc.path,
        text: editor.text(),
        revision: editor.revision(),
        generation: doc.generation,
        model: doc.model(),
        provenance: doc.provenance.as_ref(),
        selection: doc.selection.as_ref(),
        second: doc.second.as_ref(),
        elements: elements.picked(),
    })
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

fn has_extension(path: &Path, ext: &str) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

/// Mesh files the app opens (geometry only).
const MESH_EXTENSIONS: &[&str] = &["stl", "off", "3mf"];

fn is_mesh_file(path: &Path) -> bool {
    MESH_EXTENSIONS.iter().any(|e| has_extension(path, e))
}

/// Reads an STL, OFF or 3MF file (3MF in millimeters, whatever its unit).
fn read_mesh_file(path: &Path) -> Result<Mesh, String> {
    if has_extension(path, "3mf") {
        mesh_io::read_3mf_file(path).map_err(|e| e.to_string())
    } else if has_extension(path, "off") {
        mesh_io::read_off_file(path).map_err(|e| e.to_string())
    } else {
        mesh_io::read_stl_file(path).map_err(|e| e.to_string())
    }
}

fn format_point(p: geometry::glam::DVec3) -> String {
    format!("{:.2}, {:.2}, {:.2}", p.x, p.y, p.z)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Clicks at a distance from the right end of the top bar; returns the
    /// panels shown after that and whether the settings were asked for.
    fn click_on_bar(from_right: f32) -> (Layout, bool) {
        const WIDTH: f32 = 900.0;
        let ctx = egui::Context::default();
        let (mut layout, mut settings) = (Layout::default(), false);
        let pos = egui::pos2(WIDTH - from_right, 16.0);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let moved = egui::Event::PointerMoved(pos);
        for events in [vec![], vec![moved], vec![button(true)], vec![button(false)]] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(WIDTH, 600.0),
                )),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                egui::Panel::top("bar").show(ui, |ui| {
                    egui::MenuBar::new().ui(ui, |ui| {
                        let file = Some((Path::new("a/long name of a model.scad"), true));
                        settings |= window_controls(ui, &mut layout, file);
                    });
                });
            });
            output.textures_delta.clear();
        }
        (layout, settings)
    }

    #[test]
    fn the_buttons_at_the_end_of_the_top_bar_answer() {
        // 28 wide, 2 apart, after a margin of 8.
        let [settings, right, console, left] = [0.0, 30.0, 60.0, 90.0].map(|x| x + 22.0);
        assert!(click_on_bar(settings).1);
        let shown = |at| {
            let (layout, settings) = click_on_bar(at);
            assert!(!settings);
            (layout.left, layout.console, layout.right)
        };
        assert_eq!(shown(right), (true, false, false));
        assert_eq!(shown(console), (true, true, true));
        assert_eq!(shown(left), (false, false, true));
        assert_eq!(shown(400.0), (true, false, true));
    }
}
