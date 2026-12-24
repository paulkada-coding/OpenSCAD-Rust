//! `scadr`: OpenSCAD-compatible command line.
//!
//! `scadr -o out.csg input.scad` evaluates the program, prints ECHO /
//! WARNING / ERROR messages on stderr in OpenSCAD's format and writes the
//! geometry tree in `.csg` form (or writes messages to `.echo`).
//! `-o out.stl` / `-o out.off` / `-o out.3mf` also renders the geometry with the mesher
//! and writes the mesh, printing OpenSCAD's render summary on stderr.
//! Behavior and messages are documented in `docs/openscad-behavior.md` §16.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use geometry::Mesh;
use mesh_io::StlFormat;
use mesher::{RenderOptions, Shape};
use scad_eval::{EvalOptions, Evaluator, Level, Message, default_library_paths};
use scad_syntax::TextRange;

const USAGE: &str = "usage: scadr [-o output.csg|.echo|.param|.stl|.off|.3mf|-] [--export-format asciistl|binstl|stl|off|3mf|csg|echo|param] [-p file.json] [-P set_name] [-L dir]... [-D var=expr]... [--enable=feature]... input.scad";

/// Every output suffix / `--export-format` value OpenSCAD accepts.
const OPENSCAD_FORMATS: &[&str] = &[
    "stl", "asciistl", "binstl", "off", "wrl", "3mf", "csg", "dxf", "svg", "pdf", "png", "echo",
    "ast", "term", "nef3", "nefdbg", "param", "pov", "obj",
];

/// What `-o` writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExportFormat {
    Csg,
    Echo,
    Param,
    Stl(StlFormat),
    Off,
    ThreeMf,
}

impl ExportFormat {
    /// Maps an OpenSCAD format name to what we can write; `Err` for the
    /// names OpenSCAD knows but we do not support yet.
    fn from_name(name: &str) -> Result<Self, ()> {
        Ok(match name {
            "csg" => Self::Csg,
            "echo" => Self::Echo,
            "param" => Self::Param,
            // Plain "stl" is ASCII, like OpenSCAD, so scadr is a drop-in
            // replacement in existing scripts.
            "stl" | "asciistl" => Self::Stl(StlFormat::Ascii),
            "binstl" => Self::Stl(StlFormat::Binary),
            "off" => Self::Off,
            "3mf" => Self::ThreeMf,
            _ => return Err(()),
        })
    }

    fn is_geometry(self) -> bool {
        matches!(self, Self::Stl(_) | Self::Off | Self::ThreeMf)
    }
}

struct Options {
    input: PathBuf,
    output: Option<PathBuf>,
    export_format: Option<String>,
    preset_file: Option<PathBuf>,
    preset_name: Option<String>,
    library_paths: Vec<PathBuf>,
    defines: Vec<(String, String)>,
    object_function: bool,
    vector_swizzle: bool,
    import_function: bool,
}

fn enable_feature(
    feature: &str,
    object_function: &mut bool,
    vector_swizzle: &mut bool,
    import_function: &mut bool,
) {
    match feature {
        "all" => {
            *object_function = true;
            *vector_swizzle = true;
            *import_function = true;
        }
        "object-function" => *object_function = true,
        "vector-swizzle" => *vector_swizzle = true,
        "import-function" => *import_function = true,
        _ => {}
    }
}

fn parse_define(raw: &str) -> Result<(String, String), String> {
    let (name, expr) = raw
        .split_once('=')
        .ok_or_else(|| format!("-D expects 'name=expression', got '{raw}'"))?;
    let name = name.trim();
    if name.is_empty() {
        return Err(format!("-D empty variable name in '{raw}'"));
    }
    Ok((name.to_string(), expr.trim().to_string()))
}

fn parse_args() -> Result<Options, String> {
    let mut input = None;
    let mut output = None;
    let mut export_format = None;
    let mut preset_file = None;
    let mut preset_name = None;
    let mut library_paths = Vec::new();
    let mut defines = Vec::new();
    let mut object_function = false;
    let mut vector_swizzle = false;
    let mut import_function = false;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        match text.as_ref() {
            "-o" => output = Some(PathBuf::from(args.next().ok_or("-o requires a file")?)),
            "-p" => {
                preset_file = Some(PathBuf::from(args.next().ok_or("-p requires a file")?));
            }
            "-P" => {
                preset_name = Some(
                    args.next()
                        .ok_or("-P requires a parameter set name")?
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            "-L" => {
                library_paths.push(PathBuf::from(args.next().ok_or("-L requires a directory")?));
            }
            "-D" => {
                let raw = args.next().ok_or("-D requires 'name=expression'")?;
                defines.push(parse_define(&raw.to_string_lossy())?);
            }
            "-h" | "--help" => return Err(USAGE.into()),
            "--enable" => {
                let feat = args.next().ok_or("--enable requires a feature")?;
                enable_feature(
                    &feat.to_string_lossy(),
                    &mut object_function,
                    &mut vector_swizzle,
                    &mut import_function,
                );
            }
            "--export-format" => {
                let fmt = args.next().ok_or("--export-format requires a format")?;
                export_format = Some(fmt.to_string_lossy().into_owned());
            }
            // Accepted for command-line compatibility; we always use Manifold.
            "--backend" => {
                args.next().ok_or("--backend requires a value")?;
            }
            flag if flag.starts_with("--backend=") => {}
            flag if flag.starts_with("--export-format=") => {
                export_format = Some(flag["--export-format=".len()..].to_string());
            }
            flag if flag.starts_with("--enable=") => {
                let feat = &flag["--enable=".len()..];
                enable_feature(
                    feat,
                    &mut object_function,
                    &mut vector_swizzle,
                    &mut import_function,
                );
            }
            flag if flag.starts_with("--libdir=") => {
                library_paths.push(PathBuf::from(&flag["--libdir=".len()..]));
            }
            flag if flag.starts_with("-p") && flag.len() > 2 => {
                preset_file = Some(PathBuf::from(&flag[2..]));
            }
            flag if flag.starts_with("-P") && flag.len() > 2 => {
                preset_name = Some(flag[2..].to_string());
            }
            flag if flag.starts_with("-L") && flag.len() > 2 => {
                library_paths.push(PathBuf::from(&flag[2..]));
            }
            flag if flag.starts_with("-D") && flag.len() > 2 => {
                defines.push(parse_define(&flag[2..])?);
            }
            // `-o -` writes to stdout.
            flag if flag.starts_with('-') && flag != "-" => {
                return Err(format!("unknown option: {flag}"));
            }
            _ => input = Some(PathBuf::from(&arg)),
        }
    }
    for std_dir in default_library_paths() {
        if !library_paths.contains(&std_dir) {
            library_paths.push(std_dir);
        }
    }
    Ok(Options {
        input: input.ok_or(USAGE)?,
        output,
        export_format,
        preset_file,
        preset_name,
        library_paths,
        defines,
        object_function,
        vector_swizzle,
        import_function,
    })
}

fn is_stdout(path: &Path) -> bool {
    path.as_os_str() == "-"
}

/// Resolves the export format like OpenSCAD: `--export-format` (exact,
/// case-sensitive name) wins over the output suffix (case-insensitive).
/// Errors carry OpenSCAD's exact message.
fn resolve_format(output: &Path, export_format: Option<&str>) -> Result<ExportFormat, String> {
    let name = match export_format {
        Some(name) => {
            if !OPENSCAD_FORMATS.contains(&name) {
                return Err(format!(
                    "Unknown --export-format option '{name}'.  Use -h to list available options."
                ));
            }
            name.to_string()
        }
        None => {
            let suffix = if is_stdout(output) {
                String::new()
            } else {
                output
                    .extension()
                    .map(|e| e.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default()
            };
            if !OPENSCAD_FORMATS.contains(&suffix.as_str()) {
                return Err(format!(
                    "Invalid suffix {suffix}. Either add a valid suffix or specify one using the --export-format option."
                ));
            }
            suffix
        }
    };
    ExportFormat::from_name(&name)
        .map_err(|()| format!("ERROR: export format '{name}' is not supported by scadr yet."))
}

fn main() -> ExitCode {
    let options = match parse_args() {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };

    // Output checks happen before reading the input, like OpenSCAD.
    let format = match &options.output {
        Some(output) => match resolve_format(output, options.export_format.as_deref()) {
            Ok(format) => Some(format),
            Err(message) => {
                eprintln!("{message}");
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    if let Some(output) = &options.output
        && !is_stdout(output)
        && let Some(dir) = output.parent().filter(|d| !d.as_os_str().is_empty())
        && !dir.is_dir()
    {
        eprintln!(
            "\n'{}' is not a directory for output file {} - Skipping\n",
            dir.display(),
            output.display()
        );
        return ExitCode::FAILURE;
    }

    let text = match std::fs::read_to_string(&options.input) {
        Ok(text) => text,
        Err(_) => {
            eprintln!("Can't open input file '{}'!\n", options.input.display());
            return ExitCode::FAILURE;
        }
    };

    let echo_mode = format == Some(ExportFormat::Echo);
    let geometry_mode = format.is_some_and(ExportFormat::is_geometry);
    let mut log_buf = String::new();
    let input_file_name = options
        .input
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| options.input.display().to_string());

    let mut effective_defines = options.defines.clone();
    let mut param_source_text = text.clone();
    if let (Some(preset_path), Some(preset_name)) = (&options.preset_file, &options.preset_name)
        && scad_syntax::parse(&text).errors().is_empty()
    {
        let extracted = scad_customizer::extract_parameters_with_defines(&text, &options.defines);
        for warning in &extracted.warnings {
            emit_raw(
                &warning.format_openscad(&input_file_name),
                echo_mode,
                &mut log_buf,
            );
        }
        match scad_customizer::read_preset_file(preset_path) {
            Ok(preset_file) => {
                let overrides = scad_customizer::resolve_preset_overrides(
                    &preset_file,
                    preset_name,
                    &extracted.parameters,
                );
                if !overrides.is_empty() {
                    let literal_pairs: Vec<(String, String)> = overrides
                        .iter()
                        .map(|(name, val)| (name.clone(), val.to_scad_literal()))
                        .collect();
                    let edit_refs: Vec<(&str, &str)> = literal_pairs
                        .iter()
                        .map(|(n, lit)| (n.as_str(), lit.as_str()))
                        .collect();
                    if let Ok(rewritten) =
                        scad_syntax::replace_assignment_values(&param_source_text, &edit_refs)
                    {
                        param_source_text = rewritten;
                    }
                    effective_defines.extend(literal_pairs);
                }
            }
            Err(err) => {
                emit_raw(&err.format_openscad(), echo_mode, &mut log_buf);
            }
        }
    }

    // `$preview` is true for CSG / ECHO / PARAM export and false for a full
    // render, like OpenSCAD.
    let mut evaluator = Evaluator::new(EvalOptions {
        library_paths: options.library_paths,
        defines: effective_defines,
        cache: None,
        preview: !geometry_mode,
        object_function: options.object_function,
        vector_swizzle: options.vector_swizzle,
        import_function: options.import_function,
    });
    let (nodes, error) = evaluator.run(&options.input, &text);
    for message in evaluator.messages() {
        emit_message(&evaluator, message, echo_mode, &mut log_buf);
    }

    if let Some(err) = &error {
        evaluator.take_messages();
        evaluator.report_error(err);
        let reported = evaluator.take_messages();
        for message in &reported {
            emit_message(&evaluator, message, echo_mode, &mut log_buf);
        }
        for line in &err.trace {
            emit_raw(&format!("TRACE: {line}"), echo_mode, &mut log_buf);
        }
        if err.is_parse_error() {
            emit_raw(
                &format!("Can't parse file '{}'!", options.input.display()),
                echo_mode,
                &mut log_buf,
            );
            if echo_mode && let Some(output) = &options.output {
                let _ = write_bytes(output, log_buf.as_bytes());
            }
            return ExitCode::FAILURE;
        }
    }

    let (Some(output), Some(format)) = (&options.output, format) else {
        // Like OpenSCAD, an evaluation error still exits with 0.
        return ExitCode::SUCCESS;
    };
    let result = match format {
        ExportFormat::Csg => write_bytes(output, geometry::to_csg_text(&nodes).as_bytes()),
        ExportFormat::Echo => write_bytes(output, log_buf.as_bytes()),
        ExportFormat::Param => {
            let extracted = scad_customizer::extract_parameters_with_defines(
                &param_source_text,
                &options.defines,
            );
            for warning in &extracted.warnings {
                emit_raw(
                    &warning.format_openscad(&input_file_name),
                    echo_mode,
                    &mut log_buf,
                );
            }
            let title = options
                .input
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let json = scad_customizer::to_param_json(&title, &extracted.parameters);
            write_bytes(output, json.as_bytes())
        }
        ExportFormat::Stl(_) | ExportFormat::Off | ExportFormat::ThreeMf => {
            return export_geometry(&evaluator, &nodes, &options.input, output, format);
        }
    };
    if let Err(err) = result {
        eprintln!("ERROR: {err}");
        return ExitCode::FAILURE;
    }
    // Like OpenSCAD, an evaluation error still exits with 0.
    ExitCode::SUCCESS
}

/// Renders the top-level nodes and writes a 3D mesh file, with OpenSCAD's
/// messages: render warnings, `Current top level object is empty.` /
/// `... is not a 3D object.` (exit 1, no file) or the render summary.
fn export_geometry(
    evaluator: &Evaluator,
    nodes: &[geometry::csg::Node],
    input: &Path,
    output: &Path,
    format: ExportFormat,
) -> ExitCode {
    let start = Instant::now();
    // import()/surface() paths resolve against the file containing the call.
    let files: Vec<PathBuf> = evaluator.files().iter().map(|f| f.path.clone()).collect();
    let rendered = match mesher::render_with_files(nodes, &RenderOptions::default(), &files) {
        Ok(rendered) => rendered,
        Err(err) => {
            eprintln!("ERROR: {err}");
            return ExitCode::FAILURE;
        }
    };
    let elapsed = start.elapsed();
    for diagnostic in &rendered.diagnostics {
        let label = match diagnostic.level {
            mesher::Level::Warning => "WARNING",
            mesher::Level::Error => "ERROR",
        };
        let location = diagnostic.source.map_or_else(String::new, |s| {
            let in_file = evaluator.location(s.file, TextRange::new(s.start.into(), s.end.into()));
            let line = evaluator
                .files()
                .get(s.file as usize)
                .map_or(0, |f| f.index.line(s.start.into()));
            diagnostic.location(in_file, line)
        });
        eprintln!("{label}: {}{location}", diagnostic.text);
    }
    let mesh = match &rendered.shape {
        Shape::Solid(mesh) if !mesh.is_empty() => mesh,
        Shape::Planar { .. } if !rendered.shape.is_empty() => {
            eprintln!("Current top level object is not a 3D object.");
            return ExitCode::FAILURE;
        }
        _ => {
            eprintln!("Current top level object is empty.");
            return ExitCode::FAILURE;
        }
    };
    // OpenSCAD prints the 3MF color warnings before the summary.
    let colors = if format == ExportFormat::ThreeMf {
        three_mf_colors(&rendered)
    } else {
        Vec::new()
    };
    eprint!("{}", render_summary(mesh, elapsed));
    let mut bytes = Vec::new();
    let encoded = match format {
        ExportFormat::Stl(stl) => mesh_io::write_stl(mesh, &mut bytes, stl),
        ExportFormat::ThreeMf => {
            let name = |p: Option<&std::ffi::OsStr>| p.map(|s| s.to_string_lossy().into_owned());
            let options = mesh_io::ThreeMfOptions {
                title: name(input.file_name()),
                creation_date: Some(mesh_io::threemf::creation_date(std::time::SystemTime::now())),
                object_name: name(input.file_stem()).unwrap_or_else(|| "Model".into()),
                ..Default::default()
            };
            mesh_io::write_3mf(mesh, &colors, &options, &mut bytes)
        }
        _ => mesh_io::write_off(mesh, &mut bytes),
    };
    if let Err(err) = encoded
        .map_err(|e| e.to_string())
        .and_then(|()| write_bytes(output, &bytes))
    {
        eprintln!("ERROR: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// Per-triangle 3MF colors (empty when nothing is colored). Like OpenSCAD,
/// an invalid color (a channel outside 0..=1, an unparsable name) is
/// written black, with one `Invalid color in 3MF export` warning for each
/// distinct invalid color.
fn three_mf_colors(rendered: &mesher::RenderOutput) -> Vec<Option<mesh_io::Rgb8>> {
    let mut warned = std::collections::HashSet::new();
    rendered
        .triangle_colors()
        .into_iter()
        .map(|color| {
            color.map(|rgba| {
                mesh_io::rgb8(rgba).unwrap_or_else(|| {
                    if warned.insert(rgba.map(f64::to_bits)) {
                        eprintln!("WARNING: Invalid color in 3MF export");
                    }
                    [0, 0, 0]
                })
            })
        })
        .collect()
}
/// The summary OpenSCAD prints after rendering a 3D object through the
/// Manifold backend (the cache lines are omitted: we have no cache yet).
fn render_summary(mesh: &Mesh, elapsed: Duration) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "Total rendering time: {}", format_duration(elapsed));
    let _ = writeln!(s, "   Top level object is a 3D object (manifold):");
    let _ = writeln!(s, "   Status:     NoError");
    let _ = writeln!(s, "   Genus:      {}", genus(mesh));
    let _ = writeln!(s, "   {:<10}{:>8}", "Vertices:", mesh.vertices.len());
    let _ = writeln!(s, "   {:<10}{:>8}", "Facets:", mesh.triangle_count());
    s
}

/// `H:MM:SS.mmm`, as in `Total rendering time: 0:00:00.002`.
fn format_duration(d: Duration) -> String {
    let ms = d.as_millis();
    format!(
        "{}:{:02}:{:02}.{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// Manifold's genus: `1 - χ / 2` with χ = V - E + F (two disjoint cubes
/// give -1, as OpenSCAD prints).
fn genus(mesh: &Mesh) -> i64 {
    let mut edges = std::collections::HashSet::new();
    let mut used = vec![false; mesh.vertices.len()];
    for t in &mesh.triangles {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            edges.insert((a.min(b), a.max(b)));
            used[a as usize] = true;
        }
    }
    let v = used.iter().filter(|&&u| u).count() as i64;
    let chi = v - edges.len() as i64 + mesh.triangle_count() as i64;
    1 - chi / 2
}

fn write_bytes(output: &Path, bytes: &[u8]) -> Result<(), String> {
    if is_stdout(output) {
        let mut stdout = std::io::stdout().lock();
        return stdout
            .write_all(bytes)
            .and_then(|()| stdout.flush())
            .map_err(|e| format!("Can't write to stdout: {e}"));
    }
    std::fs::write(output, bytes).map_err(|e| format!("Can't write '{}': {e}", output.display()))
}

fn emit_raw(line: &str, echo_mode: bool, log_buf: &mut String) {
    if echo_mode {
        let _ = writeln!(log_buf, "{line}");
    } else {
        eprintln!("{line}");
    }
}

fn emit_message(evaluator: &Evaluator, message: &Message, echo_mode: bool, log_buf: &mut String) {
    let location = match (message.file, message.line) {
        (Some(file), Some(line)) => evaluator
            .files()
            .get(file as usize)
            .map(|f| format!(" in file {}, line {line}", f.display))
            .unwrap_or_default(),
        _ => String::new(),
    };
    match message.level {
        // Echo output has no location suffix.
        Level::Echo => emit_raw(&format!("ECHO: {}", message.text), echo_mode, log_buf),
        level => {
            emit_raw(
                &format!("{}: {}{location}", level.label(), message.text),
                echo_mode,
                log_buf,
            );
            if let Some(extra) = message.continuation {
                emit_raw(extra, echo_mode, log_buf);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use geometry::glam::DVec3;

    fn cube_mesh(offset: f64) -> Mesh {
        let mut vertices = Vec::new();
        for i in 0..8 {
            vertices.push(DVec3::new(
                f64::from(i & 1) + offset,
                f64::from((i >> 1) & 1),
                f64::from((i >> 2) & 1),
            ));
        }
        let quads = [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ];
        let triangles = quads
            .iter()
            .flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]])
            .collect();
        Mesh {
            vertices,
            triangles,
        }
    }

    #[test]
    fn formats_resolve_like_openscad() {
        let f = |out: &str, fmt: Option<&str>| resolve_format(Path::new(out), fmt);
        assert_eq!(f("a.stl", None), Ok(ExportFormat::Stl(StlFormat::Ascii)));
        assert_eq!(f("A.STL", None), Ok(ExportFormat::Stl(StlFormat::Ascii)));
        assert_eq!(
            f("a.stl", Some("binstl")),
            Ok(ExportFormat::Stl(StlFormat::Binary))
        );
        assert_eq!(
            f("a.off", Some("asciistl")),
            Ok(ExportFormat::Stl(StlFormat::Ascii))
        );
        assert_eq!(f("a.dat", Some("off")), Ok(ExportFormat::Off));
        assert_eq!(f("a.param", None), Ok(ExportFormat::Param));
        assert_eq!(f("-", Some("param")), Ok(ExportFormat::Param));
        assert_eq!(f("-", Some("csg")), Ok(ExportFormat::Csg));
        assert_eq!(
            f("a.xyz", None).unwrap_err(),
            "Invalid suffix xyz. Either add a valid suffix or specify one using the --export-format option."
        );
        assert_eq!(
            f("noext", None).unwrap_err(),
            "Invalid suffix . Either add a valid suffix or specify one using the --export-format option."
        );
        assert_eq!(
            f("a.stl", Some("STL")).unwrap_err(),
            "Unknown --export-format option 'STL'.  Use -h to list available options."
        );
        assert_eq!(f("a.3MF", None), Ok(ExportFormat::ThreeMf));
        assert!(
            f("a.wrl", None)
                .unwrap_err()
                .starts_with("ERROR: export format 'wrl'")
        );
    }

    #[test]
    fn summary_matches_openscad_layout() {
        let mut two = cube_mesh(0.0);
        let other = cube_mesh(3.0);
        let base = two.vertices.len() as u32;
        two.vertices.extend(other.vertices);
        two.triangles
            .extend(other.triangles.iter().map(|t| t.map(|i| i + base)));
        assert_eq!(genus(&cube_mesh(0.0)), 0);
        assert_eq!(
            render_summary(&two, Duration::from_millis(3_723_004)),
            "Total rendering time: 1:02:03.004\n   Top level object is a 3D object (manifold):\n   Status:     NoError\n   Genus:      -1\n   Vertices:       16\n   Facets:         24\n"
        );
    }
}
