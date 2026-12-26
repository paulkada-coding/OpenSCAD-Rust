//! Background evaluation: a dedicated thread owns the interpreter's source
//! cache and the slow meshes already computed (they are not `Send`), runs
//! `.scad` programs, meshes the result and prepares it for the 3D view, so the
//! UI never blocks. A new job cancels the one in progress.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui;
use mesher::{MeshCache, RenderOptions, RenderOutput};
use render::PreparedLayer;
use scad_eval::{EvalOptions, Evaluator, Level, Message, SourceCache};

use crate::app::{layers_of, viewport_colors};
use crate::editor::CodeMark;
use crate::selection::Provenance;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Echo,
    Warning,
    Error,
    Trace,
}

/// One console line, formatted like OpenSCAD's output.
#[derive(Debug, Clone)]
pub struct ConsoleLine {
    pub kind: LineKind,
    pub text: String,
}

/// Outcome of evaluating and meshing a program.
pub struct JobResult {
    pub generation: u64,
    pub path: PathBuf,
    /// Editor revision of the evaluated text (see [`Worker::submit`]).
    pub revision: u64,
    pub console: Vec<ConsoleLine>,
    /// `None` when evaluation or meshing failed or was cancelled.
    pub output: Option<RenderOutput>,
    /// The `color()` of each triangle of the model in `output`.
    pub colors: Vec<Option<[f64; 4]>>,
    /// `output` as the 3D view shows it.
    pub layers: Vec<PreparedLayer>,
    /// Which code produced each triangle of the solid in `output`.
    pub provenance: Option<Provenance>,
    /// Warnings and errors located in the evaluated text (the main file),
    /// for the editor to underline. Parse errors are not included: the
    /// editor finds those itself.
    pub marks: Vec<CodeMark>,
    /// Files read by the program (main file, includes, libraries), with
    /// their modification time when the job started, for auto-reload.
    pub dependencies: Vec<(PathBuf, Option<SystemTime>)>,
    pub eval_time: Duration,
    pub mesh_time: Duration,
}

struct Job {
    generation: u64,
    path: PathBuf,
    /// The code to run; `None` reads `path` from disk.
    source: Option<String>,
    revision: u64,
    defines: Vec<(String, String)>,
    cancel: Arc<AtomicBool>,
}

pub struct Worker {
    jobs: Sender<Job>,
    pub results: Receiver<JobResult>,
    generation: u64,
    current_cancel: Option<Arc<AtomicBool>>,
}

impl Worker {
    pub fn spawn(ctx: egui::Context) -> Self {
        let (job_tx, job_rx) = std::sync::mpsc::channel::<Job>();
        let (result_tx, result_rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("scad-worker".into())
            .spawn(move || {
                let cache = SourceCache::new();
                let meshes = MeshCache::new();
                while let Ok(mut job) = job_rx.recv() {
                    // Only the most recent request matters.
                    while let Ok(newer) = job_rx.try_recv() {
                        job = newer;
                    }
                    let result = run_job(&job, &cache, &meshes);
                    if result_tx.send(result).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })
            .expect("cannot start the evaluation thread");
        Self {
            jobs: job_tx,
            results: result_rx,
            generation: 0,
            current_cancel: None,
        }
    }

    /// Queues a (re)evaluation of `source`, the code of `path` (read from
    /// disk when `None`), and returns its generation number. `revision`
    /// comes back in the result, to tell which text it belongs to.
    pub fn submit(
        &mut self,
        path: PathBuf,
        source: Option<String>,
        revision: u64,
        defines: Vec<(String, String)>,
    ) -> u64 {
        if let Some(cancel) = self.current_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.generation += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        self.current_cancel = Some(cancel.clone());
        let _ = self.jobs.send(Job {
            generation: self.generation,
            path,
            source,
            revision,
            defines,
            cancel,
        });
        self.generation
    }
}

pub fn modified_time(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn run_job(job: &Job, cache: &SourceCache, meshes: &MeshCache) -> JobResult {
    let mut result = JobResult {
        generation: job.generation,
        path: job.path.clone(),
        revision: job.revision,
        console: Vec::new(),
        output: None,
        colors: Vec::new(),
        layers: Vec::new(),
        provenance: None,
        marks: Vec::new(),
        dependencies: vec![(job.path.clone(), modified_time(&job.path))],
        eval_time: Duration::ZERO,
        mesh_time: Duration::ZERO,
    };
    let read = match &job.source {
        Some(text) => Ok(text.clone()),
        None => std::fs::read_to_string(&job.path),
    };
    let text = match read {
        Ok(text) => text,
        Err(err) => {
            result.console.push(ConsoleLine {
                kind: LineKind::Error,
                text: format!("Cannot read '{}': {err}", job.path.display()),
            });
            return result;
        }
    };

    let started = Instant::now();
    let mut evaluator = Evaluator::new(EvalOptions {
        defines: job.defines.clone(),
        cache: Some(cache.clone()),
        ..EvalOptions::with_standard_libraries()
    });
    let (nodes, error) = evaluator.run(&job.path, &text);
    result.eval_time = started.elapsed();

    for file in evaluator.files().iter().skip(1) {
        if file.path.is_file() && !result.dependencies.iter().any(|(p, _)| *p == file.path) {
            result
                .dependencies
                .push((file.path.clone(), modified_time(&file.path)));
        }
    }
    // The evaluated text is the main file; -D values are separate sources.
    let main = evaluator
        .files()
        .iter()
        .position(|f| f.path == job.path && *f.text == *text)
        .map(|i| i as u32);
    for message in evaluator.messages() {
        push_message(&mut result.console, &evaluator, message);
        result.marks.extend(mark_of(message, main));
    }
    if let Some(err) = &error {
        evaluator.take_messages();
        evaluator.report_error(err);
        for message in evaluator.take_messages() {
            push_message(&mut result.console, &evaluator, &message);
            if !err.is_parse_error() {
                result.marks.extend(mark_of(&message, main));
            }
        }
        for line in &err.trace {
            result.console.push(ConsoleLine {
                kind: LineKind::Trace,
                text: format!("TRACE: {line}"),
            });
        }
        if err.is_parse_error() {
            return result;
        }
    }

    let started = Instant::now();
    let options = RenderOptions {
        cancel: Some(job.cancel.clone()),
        cache: Some(meshes.clone()),
    };
    // import()/surface() paths resolve against the file containing the call.
    let files: Vec<PathBuf> = evaluator.files().iter().map(|f| f.path.clone()).collect();
    match mesher::render_with_files(&nodes, &options, &files) {
        Ok(mut output) => {
            for diagnostic in &output.diagnostics {
                let location = diagnostic.source.map_or_else(String::new, |s| {
                    let line = evaluator
                        .files()
                        .get(s.file as usize)
                        .map_or(0, |f| f.index.line(s.start.into()));
                    diagnostic.location(location_suffix(&evaluator, s.file, line), line)
                });
                let (kind, label) = match diagnostic.level {
                    mesher::Level::Warning => (LineKind::Warning, "WARNING"),
                    mesher::Level::Error => (LineKind::Error, "ERROR"),
                };
                if let Some(s) = diagnostic.source.filter(|s| Some(s.file) == main) {
                    result.marks.push(CodeMark {
                        range: s.start as usize..s.end as usize,
                        error: diagnostic.level == mesher::Level::Error,
                        message: format!("{label}: {}", diagnostic.text),
                    });
                }
                result.console.push(ConsoleLine {
                    kind,
                    text: format!("{label}: {}{location}", diagnostic.text),
                });
            }
            // Drawings and meshes: missing ones count too, they may appear.
            for path in &output.imported_files {
                if !result.dependencies.iter().any(|(p, _)| p == path) {
                    result
                        .dependencies
                        .push((path.clone(), modified_time(path)));
                }
            }
            result.provenance = Provenance::take(&mut output, &evaluator);
            result.output = Some(output);
        }
        Err(mesher::RenderError::Cancelled) => {}
        Err(err) => result.console.push(ConsoleLine {
            kind: LineKind::Error,
            text: format!("ERROR: {err}"),
        }),
    }
    result.mesh_time = started.elapsed();
    if let Some(output) = &result.output {
        // Nobody will look at the result of a cancelled job.
        if job.cancel.load(Ordering::Relaxed) {
            result.output = None;
            return result;
        }
        result.colors = output.triangle_colors();
        let colors = viewport_colors(&result.colors);
        result.layers = layers_of(output, &colors)
            .iter()
            .map(PreparedLayer::new)
            .collect();
    }
    result
}

/// ` in file name.scad, line N` (file name only: the console is narrow).
fn location_suffix(evaluator: &Evaluator, file: u32, line: u32) -> String {
    evaluator
        .files()
        .get(file as usize)
        .map(|f| {
            let name = f.path.file_name().map_or_else(
                || f.path.display().to_string(),
                |n| n.to_string_lossy().into(),
            );
            format!(" in file {name}, line {line}")
        })
        .unwrap_or_default()
}

/// The editor mark of an interpreter message about the main file.
fn mark_of(message: &Message, main: Option<u32>) -> Option<CodeMark> {
    let span = message
        .span
        .filter(|_| message.file.is_some() && message.file == main)?;
    let error = match message.level {
        Level::Error => true,
        Level::Warning | Level::Deprecated => false,
        Level::Echo | Level::Trace => return None,
    };
    Some(CodeMark {
        range: usize::from(span.start())..usize::from(span.end()),
        error,
        message: format!("{}: {}", message.level.label(), message.text),
    })
}

fn push_message(console: &mut Vec<ConsoleLine>, evaluator: &Evaluator, message: &Message) {
    let location = match (message.file, message.line) {
        (Some(file), Some(line)) => location_suffix(evaluator, file, line),
        _ => String::new(),
    };
    let (kind, text) = match message.level {
        Level::Echo => (LineKind::Echo, format!("ECHO: {}", message.text)),
        Level::Error => (
            LineKind::Error,
            format!("ERROR: {}{location}", message.text),
        ),
        Level::Trace => (
            LineKind::Trace,
            format!("TRACE: {}{location}", message.text),
        ),
        level => (
            LineKind::Warning,
            format!("{}: {}{location}", level.label(), message.text),
        ),
    };
    console.push(ConsoleLine { kind, text });
}

#[cfg(test)]
mod tests {
    use super::*;
    use render::LayerKind;

    fn run(code: &str) -> JobResult {
        let job = Job {
            generation: 1,
            path: PathBuf::from("t.scad"),
            source: Some(code.into()),
            revision: 7,
            defines: Vec::new(),
            cancel: Arc::new(AtomicBool::new(false)),
        };
        run_job(&job, &SourceCache::default(), &MeshCache::default())
    }

    #[test]
    fn marks_locate_messages_in_the_main_file() {
        let code = "cube(size);\nx = 1;\nx = 2;\nsphere(r = -1, $fn = \"a\");\n";
        let result = run(code);
        assert_eq!(result.revision, 7);
        let texts: Vec<(&str, &str, bool)> = result
            .marks
            .iter()
            .map(|m| (&code[m.range.clone()], m.message.as_str(), m.error))
            .collect();
        // The unknown variable is underlined where it is used.
        assert!(
            texts
                .iter()
                .any(|(c, m, e)| *c == "size" && m.contains("Ignoring unknown variable") && !e),
            "{texts:?}"
        );
        assert!(
            texts.iter().all(|(_, m, _)| !m.starts_with("ECHO")),
            "{texts:?}"
        );
    }

    #[test]
    fn results_are_ready_for_the_3d_view() {
        let kinds = |code: &str| -> Vec<LayerKind> {
            run(code).layers.iter().map(PreparedLayer::kind).collect()
        };
        assert_eq!(
            kinds("cube(3); #translate([5, 0, 0]) cube(1); %cube(9);"),
            [
                LayerKind::Model,
                LayerKind::Highlight,
                LayerKind::Background
            ]
        );
        assert_eq!(kinds("circle(3);"), [LayerKind::Model]);
        assert!(kinds("x = 1;").is_empty());
        let result = run("color(\"red\") cube(3);");
        assert_eq!(result.colors, vec![Some([1.0, 0.0, 0.0, 1.0]); 12]);
    }

    #[test]
    fn imported_files_are_watched() {
        let result = run("import(\"none.svg\"); import(\"none.svg\"); import(\"none.dxf\");\n");
        let names: Vec<_> = result
            .dependencies
            .iter()
            .map(|(p, time)| (p.file_name().unwrap().to_str().unwrap(), time.is_some()))
            .collect();
        assert_eq!(
            names,
            [("t.scad", false), ("none.svg", false), ("none.dxf", false)]
        );
    }

    #[test]
    fn stopping_errors_are_marked_but_parse_errors_are_left_to_the_editor() {
        let code = "a = 1;\nassert(a == 2, \"bad\");\ncube(1);\n";
        let result = run(code);
        assert!(
            result
                .marks
                .iter()
                .any(|m| m.error && code[m.range.clone()].starts_with("assert")),
            "{:?}",
            result.marks
        );
        assert!(run("cube(1;\n").marks.is_empty());
    }
}
