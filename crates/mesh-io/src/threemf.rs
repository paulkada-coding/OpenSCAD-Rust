//! 3MF (3D Manufacturing Format) writer and reader.
//!
//! A 3MF file is a ZIP package holding `[Content_Types].xml`,
//! `_rels/.rels` (which points to the model part) and the model itself,
//! `3D/3dmodel.model`: XML with the vertices and triangles of each object,
//! the unit of measure and optional colors.
//!
//! Writer: one object in millimeters, like OpenSCAD's export. Colors go in
//! a `basematerials` group: entry 0 is the default color, used by the
//! object, and each colored triangle points to its own entry (`pid`/`p1`),
//! as OpenSCAD does. Coordinates are written with shortest round-trip
//! numbers (OpenSCAD writes 6 decimals). Colors are written opaque
//! (`#RRGGBB`): OpenSCAD writes an alpha of `00`, i.e. fully transparent.
//!
//! Reader: every object referenced by the build, through components and
//! transforms, merged into one mesh in millimeters. Parts in other model
//! files (the production extension's `path` attribute, used by slicers
//! such as Bambu Studio) are followed. Objects of type `support` and
//! `other` are skipped; colors are ignored.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use geometry::Mesh;
use geometry::glam::{DAffine3, DMat3, DVec3};

use crate::number::format_shortest;
use crate::zip::{ZipArchive, ZipWriter};

const CORE_NS: &str = "http://schemas.microsoft.com/3dmanufacturing/core/2015/02";
const PRODUCTION_NS: &str = "http://schemas.microsoft.com/3dmanufacturing/production/2015/06";
const MODEL_RELATIONSHIP: &str = "http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel";
const MODEL_PART: &str = "3D/3dmodel.model";

const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
 <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml" />
 <Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml" />
</Types>
"#;

const RELATIONSHIPS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
 <Relationship Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel" Target="/3D/3dmodel.model" Id="rel0" />
</Relationships>
"#;

/// An opaque color, 0..=255 per channel.
pub type Rgb8 = [u8; 3];

/// OpenSCAD's default model color, `#F9D72C`.
pub const DEFAULT_COLOR: Rgb8 = [0xF9, 0xD7, 0x2C];

/// Converts an OpenSCAD `color()` value (channels in 0..=1) to 8 bits per
/// channel. Observed: OpenSCAD truncates (`0.5` -> `7F`, `0.25` -> `3F`,
/// `0.998` -> `FE`). `None` when a color channel is outside 0..=1 or not a
/// number (OpenSCAD then warns `Invalid color in 3MF export` and writes
/// black). Alpha is ignored.
pub fn rgb8(rgba: [f64; 4]) -> Option<Rgb8> {
    let channel = |c: f64| (0.0..=1.0).contains(&c).then_some((c * 255.0) as u8);
    Some([channel(rgba[0])?, channel(rgba[1])?, channel(rgba[2])?])
}

/// Default `Application` metadata.
pub const APPLICATION: &str = "OpenSCAD-Rust (https://github.com/paulkada-coding/OpenSCAD-Rust)";

/// `2026-11-28T16:39:08Z`: a time in UTC, as 3MF `CreationDate` metadata.
pub fn creation_date(time: SystemTime) -> String {
    let secs = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Days since 1970-01-01 to a civil date (proleptic Gregorian calendar).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// Metadata and colors of a 3MF export.
#[derive(Debug, Clone)]
pub struct ThreeMfOptions {
    /// `Title` metadata (OpenSCAD: the input file name).
    pub title: Option<String>,
    /// `Application` metadata.
    pub application: Option<String>,
    /// `CreationDate` metadata, e.g. `2026-11-28T16:39:08Z`.
    pub creation_date: Option<String>,
    /// Name of the object.
    pub object_name: String,
    /// Color of the triangles without one of their own.
    pub default_color: Rgb8,
}

impl Default for ThreeMfOptions {
    fn default() -> Self {
        Self {
            title: None,
            application: Some(APPLICATION.into()),
            creation_date: None,
            object_name: "Model".into(),
            default_color: DEFAULT_COLOR,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ThreeMfError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("invalid 3MF: {0}")]
    Invalid(String),
}

fn invalid(message: impl Into<String>) -> ThreeMfError {
    ThreeMfError::Invalid(message.into())
}

pub fn write_3mf_file(
    mesh: &Mesh,
    colors: &[Option<Rgb8>],
    options: &ThreeMfOptions,
    path: impl AsRef<Path>,
) -> io::Result<()> {
    let mut out = BufWriter::new(File::create(path)?);
    write_3mf(mesh, colors, options, &mut out)?;
    out.flush()
}

/// Writes `mesh` as a 3MF package. `colors` is either empty or has one
/// entry per triangle (`None`: the default color).
pub fn write_3mf(
    mesh: &Mesh,
    colors: &[Option<Rgb8>],
    options: &ThreeMfOptions,
    out: &mut impl Write,
) -> io::Result<()> {
    let model = model_xml(mesh, colors, options);
    let mut zip = ZipWriter::new();
    zip.add("[Content_Types].xml", CONTENT_TYPES.as_bytes())?;
    zip.add("_rels/.rels", RELATIONSHIPS.as_bytes())?;
    zip.add(MODEL_PART, model.as_bytes())?;
    out.write_all(&zip.finish()?)
}

fn hex(c: Rgb8) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // Control characters are not allowed in XML 1.0.
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

/// The `3D/3dmodel.model` part.
fn model_xml(mesh: &Mesh, colors: &[Option<Rgb8>], options: &ThreeMfOptions) -> String {
    let colors = if colors.len() == mesh.triangles.len() {
        colors
    } else {
        &[]
    };
    // Palette: the default color first, then each color in order of first use.
    let mut palette = vec![options.default_color];
    let mut index: HashMap<Rgb8, usize> = HashMap::new();
    let triangle_color: Vec<Option<usize>> = colors
        .iter()
        .map(|c| {
            c.map(|c| {
                *index.entry(c).or_insert_with(|| {
                    palette.push(c);
                    palette.len() - 1
                })
            })
        })
        .collect();

    let mut s = String::with_capacity(64 * (mesh.vertices.len() + mesh.triangles.len()) + 1024);
    s.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = writeln!(
        s,
        "<model unit=\"millimeter\" xml:lang=\"en-US\" xmlns=\"{CORE_NS}\">"
    );
    for (name, value) in [
        ("Title", &options.title),
        ("Application", &options.application),
        ("CreationDate", &options.creation_date),
    ] {
        if let Some(value) = value {
            let _ = writeln!(s, " <metadata name=\"{name}\">{}</metadata>", escape(value));
        }
    }
    s.push_str(" <resources>\n  <basematerials id=\"1\">\n");
    for (i, &c) in palette.iter().enumerate() {
        let name = if i == 0 {
            "Default".to_string()
        } else {
            format!("Color {i}")
        };
        let _ = writeln!(s, "   <base name=\"{name}\" displaycolor=\"{}\" />", hex(c));
    }
    s.push_str("  </basematerials>\n");
    let _ = writeln!(
        s,
        "  <object id=\"2\" name=\"{}\" type=\"model\" pid=\"1\" pindex=\"0\">",
        escape(&options.object_name)
    );
    s.push_str("   <mesh>\n    <vertices>\n");
    for v in &mesh.vertices {
        let _ = writeln!(
            s,
            "     <vertex x=\"{}\" y=\"{}\" z=\"{}\" />",
            format_shortest(v.x),
            format_shortest(v.y),
            format_shortest(v.z)
        );
    }
    s.push_str("    </vertices>\n    <triangles>\n");
    for (i, &[a, b, c]) in mesh.triangles.iter().enumerate() {
        // 3MF forbids triangles that repeat a vertex.
        if a == b || b == c || a == c {
            continue;
        }
        let _ = write!(s, "     <triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\"");
        if let Some(Some(k)) = triangle_color.get(i) {
            let _ = write!(s, " pid=\"1\" p1=\"{k}\"");
        }
        s.push_str(" />\n");
    }
    s.push_str("    </triangles>\n   </mesh>\n  </object>\n </resources>\n");
    s.push_str(" <build>\n  <item objectid=\"2\" />\n </build>\n</model>\n");
    s
}

pub fn read_3mf_file(path: impl AsRef<Path>) -> Result<Mesh, ThreeMfError> {
    read_3mf(&std::fs::read(path)?)
}

/// Reads every object placed by the build of a 3MF package, merged into
/// one mesh in millimeters.
pub fn read_3mf(bytes: &[u8]) -> Result<Mesh, ThreeMfError> {
    let model = read_3mf_model(bytes)?;
    let mut mesh = model.mesh;
    if model.millimeters_per_unit != 1.0 {
        for v in &mut mesh.vertices {
            *v *= model.millimeters_per_unit;
        }
    }
    Ok(mesh)
}

/// A 3MF build in the unit of its main model part.
#[derive(Debug, Clone, PartialEq)]
pub struct ThreeMfModel {
    pub mesh: Mesh,
    pub millimeters_per_unit: f64,
}

/// Like [`read_3mf`], but in the unit declared by the main model part
/// (parts in other files are converted to it). OpenSCAD's `import()`
/// ignores the unit: an inch model imports 25.4 times smaller.
pub fn read_3mf_model(bytes: &[u8]) -> Result<ThreeMfModel, ThreeMfError> {
    let archive = ZipArchive::new(bytes)?;
    // Every model part, read and parsed once (keys in lowercase: OPC part
    // names compare case-insensitively).
    let mut texts = HashMap::new();
    for entry in &archive.entries {
        let name = entry.name.to_ascii_lowercase();
        if name.ends_with(".model") {
            let text = String::from_utf8(archive.read(entry)?)
                .map_err(|_| invalid(format!("part '{}' is not UTF-8", entry.name)))?;
            texts.insert(name, text);
        }
    }
    let mut parts = HashMap::new();
    for (name, text) in &texts {
        let document =
            roxmltree::Document::parse(text).map_err(|e| invalid(format!("{}: {e}", name)))?;
        parts.insert(name.clone(), document);
    }
    let root = root_part(&archive)?;
    let mut reader = Reader {
        parts: &parts,
        out: Mesh::default(),
    };
    let model = reader.model(&root)?;
    let unit = unit_scale(model)?;
    let build = model
        .children()
        .find(|n| is_core(*n, "build"))
        .ok_or_else(|| invalid("missing <build> element"))?;
    for item in build.children().filter(|n| is_core(*n, "item")) {
        let id = attr_u32(item, "objectid")?;
        let transform = transform(item)?;
        let path = item
            .attribute((PRODUCTION_NS, "path"))
            .map_or_else(|| root.clone(), part_name);
        reader.object(&path, id, transform, unit, 0)?;
    }
    Ok(ThreeMfModel {
        mesh: reader.out,
        millimeters_per_unit: unit,
    })
}

/// The model part named by the package relationships (usually
/// `3D/3dmodel.model`), lowercase.
fn root_part(archive: &ZipArchive) -> Result<String, ThreeMfError> {
    if let Some(rels) = archive.find("_rels/.rels") {
        let text = String::from_utf8_lossy(&archive.read(rels)?).into_owned();
        if let Ok(doc) = roxmltree::Document::parse(&text) {
            let target = doc
                .descendants()
                .filter(|n| n.tag_name().name() == "Relationship")
                .find(|n| n.attribute("Type") == Some(MODEL_RELATIONSHIP))
                .and_then(|n| n.attribute("Target"));
            if let Some(target) = target {
                return Ok(part_name(target));
            }
        }
    }
    Ok(MODEL_PART.to_ascii_lowercase())
}

struct Reader<'p, 'input> {
    parts: &'p HashMap<String, roxmltree::Document<'input>>,
    out: Mesh,
}

/// Components may nest; a cycle (invalid file) stops here.
const MAX_DEPTH: usize = 32;

impl<'p, 'input> Reader<'p, 'input> {
    /// The `<model>` element of a part.
    fn model(&self, path: &str) -> Result<roxmltree::Node<'p, 'input>, ThreeMfError> {
        let model = self
            .parts
            .get(path)
            .ok_or_else(|| invalid(format!("missing part '{path}'")))?
            .root_element();
        if !is_core(model, "model") {
            return Err(invalid(format!("missing <model> element in '{path}'")));
        }
        Ok(model)
    }

    /// Appends object `id` of part `path`, transformed.
    fn object(
        &mut self,
        path: &str,
        id: u32,
        transform: DAffine3,
        parent_unit: f64,
        depth: usize,
    ) -> Result<(), ThreeMfError> {
        if depth > MAX_DEPTH {
            return Err(invalid("components nested too deeply"));
        }
        let model = self.model(path)?;
        let id_text = id.to_string();
        let object = model
            .children()
            .filter(|n| is_core(*n, "resources"))
            .flat_map(|r| r.children())
            .find(|n| is_core(*n, "object") && n.attribute("id") == Some(id_text.as_str()))
            .ok_or_else(|| invalid(format!("object {id} not found in '{path}'")))?;
        if matches!(object.attribute("type"), Some("support" | "other")) {
            return Ok(());
        }
        // `transform` takes coordinates in the parent's unit to the main part's;
        // a part in another file is measured in that file's own unit.
        let unit = unit_scale(model)?;
        let transform = transform * DAffine3::from_scale(DVec3::splat(unit / parent_unit));
        for child in object.children() {
            if is_core(child, "mesh") {
                self.mesh(child, transform)?;
            } else if is_core(child, "components") {
                for component in child.children().filter(|n| is_core(*n, "component")) {
                    let child_id = attr_u32(component, "objectid")?;
                    let child_path = component
                        .attribute((PRODUCTION_NS, "path"))
                        .map_or_else(|| path.to_string(), part_name);
                    let child_transform = transform * self::transform(component)?;
                    self.object(&child_path, child_id, child_transform, unit, depth + 1)?;
                }
            }
        }
        Ok(())
    }

    fn mesh(&mut self, mesh: roxmltree::Node, transform: DAffine3) -> Result<(), ThreeMfError> {
        let base = self.out.vertices.len() as u32;
        let mut count = 0u32;
        for list in mesh.children() {
            if is_core(list, "vertices") {
                for v in list.children().filter(|n| is_core(*n, "vertex")) {
                    let p = DVec3::new(attr_f64(v, "x")?, attr_f64(v, "y")?, attr_f64(v, "z")?);
                    self.out.vertices.push(transform.transform_point3(p));
                    count += 1;
                }
            } else if is_core(list, "triangles") {
                for t in list.children().filter(|n| is_core(*n, "triangle")) {
                    let index = |name: &str| -> Result<u32, ThreeMfError> {
                        let i = attr_u32(t, name)?;
                        if i >= count {
                            return Err(invalid(format!("vertex index {i} out of range")));
                        }
                        Ok(base + i)
                    };
                    let tri = [index("v1")?, index("v2")?, index("v3")?];
                    // A mirroring transform turns the faces inside out.
                    if transform.matrix3.determinant() < 0.0 {
                        self.out.triangles.push([tri[0], tri[2], tri[1]]);
                    } else {
                        self.out.triangles.push(tri);
                    }
                }
            }
        }
        Ok(())
    }
}

fn is_core(node: roxmltree::Node, name: &str) -> bool {
    node.is_element()
        && node.tag_name().name() == name
        && node.tag_name().namespace() == Some(CORE_NS)
}

/// `/3D/Objects/a.model` -> `3d/objects/a.model` (a key of the parts map).
fn part_name(target: &str) -> String {
    target.trim_start_matches('/').to_ascii_lowercase()
}

fn attr<'a>(node: roxmltree::Node<'a, '_>, name: &str) -> Result<&'a str, ThreeMfError> {
    node.attribute(name).ok_or_else(|| {
        invalid(format!(
            "<{}> without the '{name}' attribute",
            node.tag_name().name()
        ))
    })
}

fn attr_u32(node: roxmltree::Node, name: &str) -> Result<u32, ThreeMfError> {
    let value = attr(node, name)?;
    value
        .trim()
        .parse()
        .map_err(|_| invalid(format!("invalid {name}=\"{value}\"")))
}

fn attr_f64(node: roxmltree::Node, name: &str) -> Result<f64, ThreeMfError> {
    let value = attr(node, name)?;
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| invalid(format!("invalid {name}=\"{value}\"")))
}

/// Millimeters per unit of the model.
fn unit_scale(model: roxmltree::Node) -> Result<f64, ThreeMfError> {
    Ok(match model.attribute("unit").unwrap_or("millimeter") {
        "micron" => 0.001,
        "millimeter" => 1.0,
        "centimeter" => 10.0,
        "inch" => 25.4,
        "foot" => 304.8,
        "meter" => 1000.0,
        other => return Err(invalid(format!("unknown unit '{other}'"))),
    })
}

/// The `transform` attribute: 12 numbers, a 3x4 matrix applied to row
/// vectors (`x' = x m00 + y m10 + z m20 + m30`).
fn transform(node: roxmltree::Node) -> Result<DAffine3, ThreeMfError> {
    let Some(text) = node.attribute("transform") else {
        return Ok(DAffine3::IDENTITY);
    };
    let m: Vec<f64> = text
        .split_whitespace()
        .map(|t| t.parse::<f64>().ok().filter(|v| v.is_finite()))
        .collect::<Option<_>>()
        .filter(|m: &Vec<f64>| m.len() == 12)
        .ok_or_else(|| invalid(format!("invalid transform \"{text}\"")))?;
    Ok(DAffine3 {
        matrix3: DMat3::from_cols(
            DVec3::new(m[0], m[1], m[2]),
            DVec3::new(m[3], m[4], m[5]),
            DVec3::new(m[6], m[7], m[8]),
        )
        .transpose(),
        translation: DVec3::new(m[9], m[10], m[11]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tetrahedron() -> Mesh {
        Mesh {
            vertices: vec![
                DVec3::new(0.0, 0.0, 0.0),
                DVec3::new(10.0, 0.0, 0.0),
                DVec3::new(0.0, 10.0, 0.0),
                DVec3::new(0.0, 0.0, 1.0 / 3.0),
            ],
            triangles: vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
        }
    }

    fn package(model: &str) -> Vec<u8> {
        let mut zip = ZipWriter::new();
        zip.add("[Content_Types].xml", CONTENT_TYPES.as_bytes())
            .unwrap();
        zip.add("_rels/.rels", RELATIONSHIPS.as_bytes()).unwrap();
        zip.add(MODEL_PART, model.as_bytes()).unwrap();
        zip.finish().unwrap()
    }

    #[test]
    fn roundtrip_is_exact() {
        let mut bytes = Vec::new();
        write_3mf(&tetrahedron(), &[], &ThreeMfOptions::default(), &mut bytes).unwrap();
        assert_eq!(read_3mf(&bytes).unwrap(), tetrahedron());
    }

    #[test]
    fn colors_and_metadata() {
        let options = ThreeMfOptions {
            title: Some("a & b.scad".into()),
            application: Some("test".into()),
            creation_date: Some("2026-11-28T16:39:08Z".into()),
            ..Default::default()
        };
        let red = Some([255, 0, 0]);
        let colors = [red, None, Some([0, 0, 255]), red];
        let xml = model_xml(&tetrahedron(), &colors, &options);
        assert!(xml.contains("<metadata name=\"Title\">a &amp; b.scad</metadata>"));
        assert!(xml.contains("<metadata name=\"CreationDate\">2026-11-28T16:39:08Z</metadata>"));
        assert!(xml.contains("<base name=\"Default\" displaycolor=\"#F9D72C\" />"));
        assert!(xml.contains("<base name=\"Color 1\" displaycolor=\"#FF0000\" />"));
        assert!(xml.contains("<base name=\"Color 2\" displaycolor=\"#0000FF\" />"));
        assert!(xml.contains("<triangle v1=\"0\" v2=\"2\" v3=\"1\" pid=\"1\" p1=\"1\" />"));
        assert!(xml.contains("<triangle v1=\"0\" v2=\"1\" v3=\"3\" />"));
        assert!(xml.contains("<triangle v1=\"0\" v2=\"3\" v3=\"2\" pid=\"1\" p1=\"2\" />"));
        assert!(xml.contains("<triangle v1=\"1\" v2=\"2\" v3=\"3\" pid=\"1\" p1=\"1\" />"));
        assert!(xml.contains("<vertex x=\"0\" y=\"0\" z=\"0.3333333333333333\" />"));
        // Colors of the wrong length are ignored.
        let plain = model_xml(&tetrahedron(), &[red], &options);
        assert!(!plain.contains("p1="));
        assert!(roxmltree::Document::parse(&xml).is_ok());
    }

    #[test]
    fn creation_dates() {
        use std::time::Duration;
        let at = |s: u64| creation_date(UNIX_EPOCH + Duration::from_secs(s));
        assert_eq!(at(0), "1970-01-01T00:00:00Z");
        assert_eq!(at(951_825_600), "2000-02-29T12:00:00Z");
        assert_eq!(at(1_798_389_548), "2026-12-27T16:39:08Z");
    }

    #[test]
    fn color_conversion_truncates_like_openscad() {
        assert_eq!(rgb8([1.0, 0.0, 0.5, 1.0]), Some([255, 0, 127]));
        assert_eq!(rgb8([0.25, 0.998, 0.3, 0.0]), Some([63, 254, 76]));
        assert_eq!(rgb8([2.0, 0.0, 0.5, 1.0]), None);
        assert_eq!(rgb8([-1.0; 4]), None);
        assert_eq!(rgb8([f64::NAN, 0.0, 0.0, 1.0]), None);
    }

    #[test]
    fn units_transforms_and_components() {
        let model = format!(
            r#"<?xml version="1.0"?>
<model unit="inch" xmlns="{CORE_NS}">
 <resources>
  <object id="1" type="model"><mesh>
   <vertices><vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/><vertex x="0" y="1" z="0"/><vertex x="0" y="0" z="1"/></vertices>
   <triangles><triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="1" v3="3"/><triangle v1="0" v2="3" v3="2"/><triangle v1="1" v2="2" v3="3"/></triangles>
  </mesh></object>
  <object id="2" type="support"><components><component objectid="1"/></components></object>
  <object id="3" type="model"><components><component objectid="1" transform="1 0 0 0 1 0 0 0 1 10 0 0"/></components></object>
 </resources>
 <build>
  <item objectid="1"/>
  <item objectid="2"/>
  <item objectid="3" transform="-1 0 0 0 1 0 0 0 1 0 0 0"/>
 </build>
</model>"#
        );
        let mesh = read_3mf(&package(&model)).unwrap();
        // The support object is skipped: two tetrahedra.
        assert_eq!(mesh.triangles.len(), 8);
        assert_eq!(mesh.vertices[1], DVec3::new(25.4, 0.0, 0.0));
        // Component moved by 10 inches, then mirrored by the build item.
        assert_eq!(mesh.vertices[4], DVec3::new(-254.0, 0.0, 0.0));
        assert_eq!(mesh.vertices[5], DVec3::new(-279.4, 0.0, 0.0));
        // Both tetrahedra keep a positive volume despite the mirror.
        let v = 25.4f64.powi(3) / 6.0;
        assert!((mesh.volume() - 2.0 * v).abs() < 1e-6, "{}", mesh.volume());
        // In the file's own unit, as OpenSCAD's import() reads it.
        let raw = read_3mf_model(&package(&model)).unwrap();
        assert_eq!(raw.millimeters_per_unit, 25.4);
        assert_eq!(raw.mesh.vertices[4], DVec3::new(-10.0, 0.0, 0.0));
    }

    #[test]
    fn production_paths() {
        let part = format!(
            r#"<model unit="millimeter" xmlns="{CORE_NS}"><resources><object id="7" type="model"><mesh>
<vertices><vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/><vertex x="0" y="1" z="0"/></vertices>
<triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object></resources><build/></model>"#
        );
        let root = format!(
            r#"<model unit="millimeter" xmlns="{CORE_NS}" xmlns:p="{PRODUCTION_NS}"><resources>
<object id="1" type="model"><components><component p:path="/3D/Objects/object_1.model" objectid="7" transform="1 0 0 0 1 0 0 0 1 0 0 5"/></components></object>
</resources><build><item objectid="1"/></build></model>"#
        );
        let mut zip = ZipWriter::new();
        zip.add("_rels/.rels", RELATIONSHIPS.as_bytes()).unwrap();
        zip.add(MODEL_PART, root.as_bytes()).unwrap();
        zip.add("3D/Objects/object_1.model", part.as_bytes())
            .unwrap();
        let mesh = read_3mf(&zip.finish().unwrap()).unwrap();
        assert_eq!(mesh.triangles, vec![[0, 1, 2]]);
        assert_eq!(mesh.vertices[2], DVec3::new(0.0, 1.0, 5.0));
    }

    #[test]
    fn errors() {
        assert!(read_3mf(b"solid x\nendsolid x\n").is_err());
        let bad_index = format!(
            r#"<model xmlns="{CORE_NS}"><resources><object id="1"><mesh><vertices><vertex x="0" y="0" z="0"/></vertices>
<triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object></resources><build><item objectid="1"/></build></model>"#
        );
        assert!(read_3mf(&package(&bad_index)).is_err());
        let missing = format!(
            r#"<model xmlns="{CORE_NS}"><resources/><build><item objectid="9"/></build></model>"#
        );
        assert!(read_3mf(&package(&missing)).is_err());
    }
}
