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
use geometry::{Aabb, Mesh};
use mesh_io::StlFormat;
use mesher::{RenderOutput, Shape};
use render::{LayerKind, LayerMesh, Projection, ViewPreset};

use crate::customizer::{self, CustomizerEvent, CustomizerState, PersistedCustomizer};
use crate::editor::{self, Editor, EditorEvent};
use crate::elements::{Click, Elements, PickMode};
use crate::selection::{self, Provenance, Selection, SelectionEvent};
use crate::settings::{self, FrameRate, PanelSide, Settings};
use crate::update::{self, InstallMode, UpdateEvent, UpdateManager, UpdatePersistence};
use crate::worker::{ConsoleLine, JobResult, LineKind, Worker, modified_time};
use viewer::{PickRay, Viewport, ViewportResponse};

const OPEN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::O);
const SAVE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::S);
const EXPORT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::E);
const EXPORT_3MF: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::E);
const RELOAD: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::F5);
const FIT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::F);
const CLEAR_SELECTION: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::Escape);

/// How often open files are checked for changes on disk.
const WATCH_INTERVAL: Duration = Duration::from_millis(500);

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

struct Document {
    path: PathBuf,
    kind: DocumentKind,
    /// The code (`.scad` only).
    editor: Option<Editor>,
    /// Editor revision of the code behind `provenance`.
    evaluated_revision: u64,
    /// The exportable solid, when the result is 3D.
    solid: Option<Mesh>,
    /// Color of each triangle of `solid` (outermost `color()`), empty when
    /// nothing is colored: written to 3MF exports.
    colors: Vec<Option<[f64; 4]>>,
    /// Which code produced each triangle of `solid` (`.scad` only).
    provenance: Option<Provenance>,
    /// The picked code, highlighted in the viewport.
    selection: Option<Selection>,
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
            solid: None,
            colors: Vec::new(),
            provenance: None,
            selection: None,
            is_planar: false,
            stats: None,
            pending: None,
            framed: false,
            timings: None,
        }
    }
}

struct PendingMesh {
    path: PathBuf,
    result: Receiver<Result<Mesh, String>>,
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
    worker: Worker,
    document: Option<Document>,
    customizer: Option<CustomizerState>,
    persisted_customizer: PersistedCustomizer,
    show_customizer: bool,
    loading_mesh: Option<PendingMesh>,
    console: Vec<ConsoleLine>,
    show_console: bool,
    show_editor: bool,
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
        let mut update = UpdateManager::new(UpdatePersistence::load(cc.storage));
        if settings.check_updates_at_startup {
            update.maybe_start_startup_check(&cc.egui_ctx);
        }

        let mut app = Self {
            viewport: Viewport::new(&render_state.device),
            elements: Elements::default(),
            render_state,
            worker: Worker::spawn(cc.egui_ctx.clone()),
            document: None,
            customizer: None,
            persisted_customizer: PersistedCustomizer::load(cc.storage),
            show_customizer: true,
            loading_mesh: None,
            console: Vec::new(),
            show_console: true,
            show_editor: true,
            unsaved_prompt: None,
            close_confirmed: false,
            last_watch: Instant::now(),
            status: Status::Info("Ready".into()),
            gpu_name,
            settings,
            settings_open: false,
            about_open: false,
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
        self.elements.model_changed();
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
            let _ = sender.send(read_mesh_file(&source));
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
            Ok(mesh) => {
                let reloading = self
                    .document
                    .as_ref()
                    .is_some_and(|d| d.path == path && d.kind == DocumentKind::Mesh);
                if !reloading {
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
                self.show_geometry(&[LayerMesh {
                    kind: LayerKind::Model,
                    mesh: &mesh,
                    colors: None,
                }]);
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
        if let Some(editor) = &mut doc.editor {
            editor.set_marks(result.revision, &result.marks);
        }

        let Some(output) = result.output else {
            // Keep showing the last good geometry while the file is fixed.
            self.status = Status::Error(format!("{name}: error, see console"));
            self.show_console = true;
            return;
        };
        doc.timings = Some((result.eval_time, result.mesh_time));
        let has_errors = self.console.iter().any(|l| l.kind == LineKind::Error);
        let timing = format!(
            "eval {} ms · mesh {} ms",
            result.eval_time.as_millis(),
            result.mesh_time.as_millis()
        );
        self.status = if has_errors {
            Status::Error(format!("{name}: error, see console ({timing})"))
        } else {
            Status::Info(format!("{name} · {timing}"))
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
        doc.colors = if doc.solid.is_some() {
            output.triangle_colors()
        } else {
            Vec::new()
        };
        doc.provenance = result.provenance.filter(|_| doc.solid.is_some());
        // Keep the selection while the code it points to is unchanged
        // (e.g. a new Customizer value). Selected faces and edges are not
        // kept, nor is their code.
        let code_mode = self.elements.mode() == PickMode::Code;
        doc.selection = doc
            .selection
            .take()
            .filter(|_| code_mode)
            .zip(doc.provenance.as_ref())
            .and_then(|(old, provenance)| provenance.carry_over(&old));
        let frame = !doc.framed;
        doc.framed = true;

        let colors = viewport_colors(&doc.colors);
        let layers = layers_of(&output, &colors);
        self.show_geometry(&layers);
        self.update_highlight(false);
        if frame {
            self.viewport.fit();
        }
    }

    fn show_geometry(&mut self, layers: &[LayerMesh<'_>]) {
        let fit = self
            .document
            .as_ref()
            .is_some_and(|d| d.kind == DocumentKind::Mesh);
        self.viewport
            .set_layers(&self.render_state.device, layers, fit);
        self.elements.model_changed();
    }

    // ---------------------------------------------------------- selection

    /// Handles the mouse over the 3D view, according to the selection mode.
    fn handle_viewport(&mut self, response: ViewportResponse, ctx: &egui::Context) {
        if self.elements.mode() == PickMode::Code {
            if let Some(ray) = response.click {
                self.pick(ray);
            }
            return;
        }
        if let Some(doc) = &self.document {
            let labels = doc.provenance.as_ref().map(Provenance::triangle_labels);
            self.elements.prepare(doc.solid.as_ref(), labels, ctx);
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
        let click = self.elements.click(&ray, extend);
        let Some(doc) = &mut self.document else {
            return;
        };
        match click {
            Click::NotReady | Click::Unchanged => {}
            Click::Cleared => {
                doc.selection = None;
                self.update_highlight(false);
            }
            Click::Selected { triangle } => {
                doc.selection = doc.provenance.as_ref().and_then(|p| p.select(triangle));
                self.update_highlight(true);
            }
        }
    }

    fn set_pick_mode(&mut self, mode: PickMode) {
        let device = &self.render_state.device;
        self.elements.set_mode(mode, &mut self.viewport, device);
        if let Some(doc) = &mut self.document {
            doc.selection = None;
        }
        self.update_highlight(false);
    }

    /// Selects the code that produced the clicked triangle; a click beside
    /// the model clears the selection.
    fn pick(&mut self, ray: PickRay) {
        let Some(doc) = &mut self.document else {
            return;
        };
        let hit = doc
            .solid
            .as_ref()
            .and_then(|mesh| mesh.raycast(ray.origin, ray.direction));
        let Some(hit) = hit else {
            if doc.selection.take().is_some() {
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
        let Some(selection) = selection else {
            self.status = Status::Info("No source information for this part of the model".into());
            return;
        };
        let link = selection.current();
        self.status = Status::Info(format!(
            "{} — {}",
            link.location.summary(),
            link.location.describe()
        ));
        doc.selection = Some(selection);
        self.update_highlight(true);
    }

    fn handle_selection_event(&mut self, event: SelectionEvent) {
        let Some(doc) = &mut self.document else {
            return;
        };
        match event {
            SelectionEvent::None => {}
            SelectionEvent::Level(level) => {
                if let Some(selection) = &mut doc.selection {
                    selection.level = level;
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
        let highlight = match (&mut doc.selection, &doc.provenance, &doc.solid) {
            (Some(selection), Some(provenance), Some(model)) => {
                let mesh = provenance.highlight(model, selection.current().source);
                selection.triangles = mesh.triangle_count();
                Some(mesh)
            }
            _ => None,
        };
        // In the other modes the blue is for the selected faces and edges.
        if code_mode {
            self.viewport.set_selection(device, highlight.as_ref());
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
        let typing = ctx.egui_wants_keyboard_input();
        if !typing && ctx.input_mut(|i| i.consume_shortcut(&FIT)) {
            self.viewport.fit();
        }
        let has_selection = self
            .document
            .as_ref()
            .is_some_and(|d| d.selection.is_some())
            || self.elements.has_selection();
        if !typing && has_selection && ctx.input_mut(|i| i.consume_shortcut(&CLEAR_SELECTION)) {
            self.handle_selection_event(SelectionEvent::Clear);
        }
        if !typing && let Some(mode) = self.elements.take_mode_key(ctx) {
            self.set_pick_mode(mode);
        }
    }

    // -------------------------------------------------------------------- UI

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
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
                ui.checkbox(&mut self.show_editor, "Editor");
                ui.checkbox(&mut self.show_customizer, "Parameters");
                ui.checkbox(&mut self.show_console, "Console");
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
                ui.separator();
                if ui.button(format!("About {}", crate::APP_NAME)).clicked() {
                    self.about_open = true;
                }
            });
        });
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

    fn model_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Model");
        ui.add_space(4.0);
        let Some(doc) = &self.document else {
            ui.label("No model loaded.");
            ui.add_space(8.0);
            ui.weak("Drop a .scad or .stl file into the window or use File → Open.");
            return;
        };

        egui::Grid::new("model_info")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label("File");
                ui.label(file_name(&doc.path))
                    .on_hover_text(doc.path.display().to_string());
                ui.end_row();
                if let Some(stats) = &doc.stats {
                    let size = stats.bounds.size();
                    ui.label("Type");
                    ui.label(if doc.is_planar { "2D" } else { "3D" });
                    ui.end_row();
                    ui.label("Triangles");
                    ui.label(stats.triangles.to_string());
                    ui.end_row();
                    ui.label("Vertices");
                    ui.label(stats.vertices.to_string());
                    ui.end_row();
                    ui.label("Size");
                    ui.label(format!("{:.2} × {:.2} × {:.2} mm", size.x, size.y, size.z));
                    ui.end_row();
                    ui.label("Min");
                    ui.label(format_point(stats.bounds.min));
                    ui.end_row();
                    ui.label("Max");
                    ui.label(format_point(stats.bounds.max));
                    ui.end_row();
                    if let Some(volume) = stats.volume {
                        ui.label("Volume");
                        ui.label(format!("{volume:.2} mm³"));
                        ui.end_row();
                    }
                    ui.label("Surface");
                    ui.label(format!("{:.2} mm²", stats.area));
                    ui.end_row();
                }
                if let Some((eval, mesh)) = doc.timings {
                    ui.label("Evaluation");
                    ui.label(format!("{} ms", eval.as_millis()));
                    ui.end_row();
                    ui.label("Geometry");
                    ui.label(format!("{} ms", mesh.as_millis()));
                    ui.end_row();
                }
            });

        let mut event = SelectionEvent::None;
        if self.elements.mode() != PickMode::Code {
            if doc.solid.is_some() {
                ui.add_space(12.0);
                ui.separator();
                if self.elements.panel_ui(ui, doc.selection.as_ref()) {
                    event = SelectionEvent::Clear;
                }
            }
        } else if doc.kind == DocumentKind::Scad && doc.solid.is_some() {
            ui.add_space(12.0);
            ui.separator();
            event = selection::selection_ui(ui, doc.selection.as_ref());
        }

        ui.add_space(12.0);
        ui.separator();
        if doc.kind == DocumentKind::Scad {
            ui.weak(
                "The model follows the code as you type. Changes saved by another editor are \
                 loaded automatically.",
            );
            ui.add_space(4.0);
        }
        ui.weak(
            "Left: orbit · Right/middle or Shift: pan · Wheel: zoom · Double-click or F: fit · \
             Click: select",
        );
        self.handle_selection_event(event);
    }

    fn console_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong("Console");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Clear").clicked() {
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
                ui.heading(format!("{} v{}", crate::APP_NAME, crate::APP_VERSION));
                ui.add_space(4.0);
                ui.label(env!("CARGO_PKG_DESCRIPTION"));
                ui.add_space(8.0);
                ui.label("License: GPL-3.0-or-later");
                ui.hyperlink_to(update::repository_url(), update::repository_url());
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

    fn status_bar(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let downloading = self.update.download_status_text();
            let busy = downloading.is_some()
                || self.update.is_checking()
                || self.loading_mesh.is_some()
                || self.document.as_ref().is_some_and(|d| d.pending.is_some());
            if busy {
                ui.spinner();
            }
            if let Some(text) = downloading {
                ui.label(text);
                if ui.small_button("Cancel").clicked() {
                    self.update.cancel_download();
                }
            } else {
                match &self.status {
                    Status::Info(text) => {
                        ui.label(text);
                    }
                    Status::Error(text) => {
                        ui.colored_label(ui.visuals().error_fg_color, text);
                    }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.weak(&self.gpu_name);
            });
        });
    }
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
        self.unsaved_prompt(&ctx);

        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        if self.update.notice_release().is_some() {
            egui::Panel::top("update_notice").show(ui, |ui| self.update_notice_banner(ui, &ctx));
        }
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        if self.show_console {
            egui::Panel::bottom("console")
                .resizable(true)
                .default_size(170.0)
                .min_size(60.0)
                .show(ui, |ui| self.console_panel(ui));
        }
        let has_editor = self.document.as_ref().is_some_and(|d| d.editor.is_some());
        if self.show_editor && has_editor {
            egui::Panel::left("editor")
                .resizable(true)
                .default_size(480.0)
                .min_size(200.0)
                .show(ui, |ui| self.editor_panel(ui));
        }
        egui::Panel::left("model")
            .default_size(260.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.model_panel(ui));
            });
        if self.show_customizer && self.customizer.is_some() {
            let panel = match self.settings.customizer_side {
                PanelSide::Right => egui::Panel::right("parameters"),
                PanelSide::Left => egui::Panel::left("parameters"),
            };
            panel
                .resizable(true)
                .default_size(320.0)
                .min_size(240.0)
                .show(ui, |ui| self.customizer_panel(ui));
        }

        egui::Panel::top("pick_mode").show(ui, |ui| {
            if let Some(mode) = self.elements.mode_ui(ui) {
                self.set_pick_mode(mode);
            }
        });
        let render_state = self.render_state.clone();
        let response = egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.viewport.ui(ui, &render_state))
            .inner;
        self.handle_viewport(response, &ctx);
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
