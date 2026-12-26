// No console window for release builds started from Explorer.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod customizer;
mod editor;
mod elements;
mod history;
mod icons;
mod look;
mod selection;
mod settings;
mod tools;
mod tree;
mod update;
mod worker;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, anyhow, bail};
use eframe::{egui, egui_wgpu};
use render::{HeadlessGpu, OrbitCamera, Scene};

pub const APP_NAME: &str = "PromptSCAD";

/// Folder name for the saved settings and the state of the window.
const APP_ID: &str = "promptscad";

/// `APP_ID` up to version 0.4.0, when the app was called OpenSCAD-Rust.
const OLD_APP_ID: &str = "openscad-rust";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const ICON: &[u8] = include_bytes!("../assets/icon.png");
const USAGE: &str = "usage: app [file.scad|file.stl|file.3mf] | app --render-png <input.scad|.stl|.3mf> <output.png> [WIDTHxHEIGHT]";

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(
        // wgpu_hal at warn level reports harmless Vulkan loader registry noise.
        env_logger::Env::default()
            .default_filter_or("info,wgpu_core=warn,wgpu_hal=error,naga=warn"),
    )
    .init();

    let mut args = std::env::args_os().skip(1);
    match args.next() {
        Some(flag) if flag == "--render-png" => {
            let input = PathBuf::from(args.next().context(USAGE)?);
            let output = PathBuf::from(args.next().context(USAGE)?);
            let size = match args.next() {
                Some(size) => parse_size(&size.to_string_lossy())?,
                None => (1280, 800),
            };
            render_png(&input, &output, size)
        }
        Some(flag) if flag == "--help" || flag == "-h" => {
            println!("{USAGE}");
            Ok(())
        }
        first => run_gui(first.map(PathBuf::from)),
    }
}

/// Copies the settings saved under the old name of the app, the first time it
/// starts with the new one.
fn keep_old_settings(old: &Path, new: &Path) -> std::io::Result<()> {
    const FILE: &str = "app.ron";
    let (from, to) = (old.join(FILE), new.join(FILE));
    if to.exists() || !from.is_file() {
        return Ok(());
    }
    std::fs::create_dir_all(new)?;
    std::fs::copy(from, to).map(|_| ())
}

fn run_gui(initial: Option<PathBuf>) -> anyhow::Result<()> {
    if let (Some(old), Some(new)) = (eframe::storage_dir(OLD_APP_ID), eframe::storage_dir(APP_ID))
        && let Err(err) = keep_old_settings(&old, &new)
    {
        log::warn!("Cannot copy the settings of {OLD_APP_ID}: {err}");
    }
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_app_id(APP_ID)
        .with_inner_size([1400.0, 900.0])
        .with_min_inner_size([640.0, 400.0])
        .with_drag_and_drop(true);
    match eframe::icon_data::from_png_bytes(ICON) {
        Ok(icon) => viewport = viewport.with_icon(Arc::new(icon)),
        Err(err) => log::warn!("Cannot decode application icon: {err}"),
    }
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: egui_wgpu::WgpuConfiguration {
            wgpu_setup: egui_wgpu::WgpuSetupCreateNew {
                // Prefer the discrete GPU on hybrid systems.
                power_preference: egui_wgpu::wgpu::PowerPreference::HighPerformance,
                ..egui_wgpu::WgpuSetupCreateNew::without_display_handle()
            }
            .into(),
            ..Default::default()
        },
        ..Default::default()
    };
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| Ok(Box::new(app::ViewerApp::new(cc, initial)?))),
    )
    .map_err(|err| anyhow!("{err}"))
}

/// Renders a `.scad`, STL or 3MF file to a PNG without opening a window,
/// as the viewport shows it (`color()` colors, `#` and `%` layers).
fn render_png(
    input: &PathBuf,
    output: &PathBuf,
    (width, height): (u32, u32),
) -> anyhow::Result<()> {
    let is_scad = input
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("scad"));
    let (mesh, rendered) = if is_scad {
        (None, Some(render_scad(input)?))
    } else if input
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("3mf"))
    {
        let mesh = mesh_io::read_3mf_file(input)
            .with_context(|| format!("reading {}", input.display()))?;
        (Some(mesh), None)
    } else {
        let mesh = mesh_io::read_stl_file(input)
            .with_context(|| format!("reading {}", input.display()))?;
        (Some(mesh), None)
    };
    let gpu = HeadlessGpu::new()?;
    log::info!(
        "GPU: {} · {:?}",
        gpu.adapter_info.name,
        gpu.adapter_info.backend
    );

    let mut scene = Scene::new(&gpu.device);
    if let Some(mesh) = &mesh {
        scene.set_mesh(&gpu.device, mesh);
    }
    if let Some(rendered) = &rendered {
        let colors = app::viewport_colors(&rendered.triangle_colors());
        scene.set_layers(&gpu.device, &app::layers_of(rendered, &colors));
    }
    let mut camera = OrbitCamera::default();
    if let Some((min, max)) = scene.bounds() {
        camera.fit(min, max);
    }
    render::render_image(&gpu, &mut scene, &camera, width, height)?
        .save_png(output)
        .with_context(|| format!("writing {}", output.display()))?;
    log::info!("Saved {}", output.display());
    Ok(())
}

/// Evaluates and meshes a `.scad` file, printing its messages on stderr.
fn render_scad(input: &PathBuf) -> anyhow::Result<mesher::RenderOutput> {
    let text =
        std::fs::read_to_string(input).with_context(|| format!("reading {}", input.display()))?;
    let mut evaluator =
        scad_eval::Evaluator::new(scad_eval::EvalOptions::with_standard_libraries());
    let (nodes, error) = evaluator.run(input, &text);
    for message in evaluator.messages() {
        eprintln!("{}: {}", message.level.label(), message.text);
    }
    if let Some(err) = error {
        evaluator.report_error(&err);
        for message in evaluator.take_messages() {
            eprintln!("{}: {}", message.level.label(), message.text);
        }
        if err.is_parse_error() {
            bail!("{}: syntax error", input.display());
        }
    }
    let files: Vec<PathBuf> = evaluator.files().iter().map(|f| f.path.clone()).collect();
    let output = mesher::render_with_files(&nodes, &mesher::RenderOptions::default(), &files)?;
    for diagnostic in &output.diagnostics {
        eprintln!("{}", diagnostic.text);
    }
    Ok(output)
}

fn parse_size(text: &str) -> anyhow::Result<(u32, u32)> {
    let Some((w, h)) = text.split_once(['x', 'X']) else {
        bail!("invalid size {text:?}, expected WIDTHxHEIGHT");
    };
    let (w, h): (u32, u32) = (w.trim().parse()?, h.trim().parse()?);
    if w == 0 || h == 0 || w > 8192 || h > 8192 {
        bail!("size out of range: {w}x{h}");
    }
    Ok((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_of_the_old_name_are_copied_once() {
        let base = std::env::temp_dir().join(format!("promptscad-settings-{}", std::process::id()));
        let (old, new) = (base.join("old"), base.join("new").join("data"));
        // Nothing saved under the old name.
        keep_old_settings(&old, &new).unwrap();
        assert!(!new.exists());

        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("app.ron"), "old").unwrap();
        keep_old_settings(&old, &new).unwrap();
        assert_eq!(std::fs::read_to_string(new.join("app.ron")).unwrap(), "old");

        // Later changes are not overwritten.
        std::fs::write(new.join("app.ron"), "new").unwrap();
        keep_old_settings(&old, &new).unwrap();
        assert_eq!(std::fs::read_to_string(new.join("app.ron")).unwrap(), "new");
        std::fs::remove_dir_all(&base).unwrap();
    }
}
