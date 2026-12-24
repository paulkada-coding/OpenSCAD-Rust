//! DXF outlines for `import()`.
//!
//! Rules observed with OpenSCAD (documented in `docs/openscad-behavior.md`):
//! - `LINE`, `LWPOLYLINE` (straight segments only, bulges ignored), `CIRCLE`,
//!   `ARC`, `ELLIPSE` and `INSERT` are read, wherever they are; other
//!   entities are reported with their count;
//! - everything becomes line segments whose ends are snapped to a grid of
//!   1/1024 units, a point within one grid step of an earlier one joining it;
//! - segments are chained into outlines, filled with the even-odd rule.

use std::collections::HashMap;

use geometry::csg::Segments;
use geometry::glam::DVec2;

use crate::fragments::{clamp_count, cos_degrees, fragments, sin_degrees};

/// Steps per unit of the grid that joins segment ends.
const GRID: f64 = 1024.0;

/// More segments than this (nested block references can multiply without
/// end) stop the import.
const MAX_LINES: usize = 4_000_000;

pub struct DxfOptions<'a> {
    pub layer: Option<&'a str>,
    pub origin: DVec2,
    pub scale: f64,
    pub tessellation: Segments,
}

#[derive(Debug, Default)]
pub struct Dxf {
    /// Outlines, to be filled with the even-odd rule.
    pub contours: Vec<Vec<DVec2>>,
    /// Smallest and largest coordinates of every segment, also of those
    /// that enclose nothing (`center = true` counts them).
    pub bounds: Option<(DVec2, DVec2)>,
    /// Ignored entity types with their number.
    pub unsupported: Vec<(String, usize)>,
    /// Syntax problems, without the file name OpenSCAD appends.
    pub problems: Vec<String>,
}

/// A segment between two grid points.
type Line = [DVec2; 2];

#[derive(Default)]
struct Block {
    base: DVec2,
    lines: Vec<Line>,
}

/// One entity: its type and its group codes in file order.
struct Entity<'a> {
    kind: &'a str,
    values: Vec<(i32, &'a str)>,
}

impl<'a> Entity<'a> {
    /// Last value of a group code.
    fn text(&self, code: i32) -> Option<&'a str> {
        let mut found = self.values.iter().rev().filter(|(c, _)| *c == code);
        found.next().map(|(_, v)| *v)
    }
}

struct Reader<'a> {
    options: &'a DxfOptions<'a>,
    out: Dxf,
    lines: Vec<Line>,
    blocks: HashMap<&'a str, Block>,
    /// The block being defined.
    block: Option<(&'a str, Block)>,
    /// Whether the current section holds table records or the like.
    records: bool,
}

pub fn read(text: &str, options: &DxfOptions) -> Dxf {
    let mut reader = Reader {
        options,
        out: Dxf::default(),
        lines: Vec::new(),
        blocks: HashMap::new(),
        block: None,
        records: false,
    };
    let mut entity: Option<Entity> = None;
    let mut rows = text.lines();
    while let Some(code) = rows.next() {
        let Some(value) = rows.next() else { break };
        let (code, value) = (code.trim(), value.trim());
        let Ok(code) = code.parse::<i32>() else {
            reader
                .out
                .problems
                .push(format!("Illegal ID '{code}' in `"));
            break;
        };
        if code != 0 {
            if let Some(entity) = &mut entity {
                entity.values.push((code, value));
            }
            continue;
        }
        if let Some(done) = entity.take() {
            reader.entity(&done);
        }
        entity = Some(Entity {
            kind: value,
            values: Vec::new(),
        });
    }
    if let Some(done) = entity.take() {
        reader.entity(&done);
    }
    let mut out = reader.out;
    // OpenSCAD's order comes from a hash table; for the few entity types of
    // a normal file it is usually the reverse of the file's.
    out.unsupported.reverse();
    let mut grid = Grid::default();
    let ends: Vec<[Cell; 2]> = reader
        .lines
        .iter()
        .map(|l| l.map(|p| grid.snap(p)))
        .collect();
    for p in ends.iter().flatten().map(|c| c.point()) {
        let (min, max) = out.bounds.unwrap_or((p, p));
        out.bounds = Some((min.min(p), max.max(p)));
    }
    out.contours = outlines(ends);
    out
}

impl<'a> Reader<'a> {
    fn entity(&mut self, e: &Entity<'a>) {
        match e.kind {
            "SECTION" => {
                // Records of these sections are not entities.
                let name = e.text(2).unwrap_or("");
                self.records = matches!(name, "CLASSES" | "TABLES" | "OBJECTS");
                return;
            }
            "ENDSEC" | "EOF" | "DIMENSION" => return,
            "BLOCK" => {
                // Its base point is read like its contents, unscaled.
                self.block = Some(Default::default());
                let base = self.point(e, 10, 20).unwrap_or_default();
                let name = e.text(2).unwrap_or("");
                self.block = Some((
                    name,
                    Block {
                        base,
                        lines: Vec::new(),
                    },
                ));
                return;
            }
            "ENDBLK" => {
                if let Some((name, block)) = self.block.take() {
                    self.blocks.insert(name, block);
                }
                return;
            }
            _ => {}
        }
        // Block contents are read whatever their layer; what counts is the
        // layer of the reference to the block.
        if self.block.is_none()
            && let Some(layer) = self.options.layer
            && e.text(8).unwrap_or("") != layer
        {
            return;
        }
        let lines = match e.kind {
            "LINE" => self.line(e),
            "LWPOLYLINE" => self.polyline(e),
            "CIRCLE" => self.circle(e),
            "ARC" => self.arc(e),
            "ELLIPSE" => self.ellipse(e),
            "INSERT" => self.insert(e),
            _ if self.records => return,
            _ => {
                let list = &mut self.out.unsupported;
                match list.iter_mut().find(|(k, _)| k == e.kind) {
                    Some((_, n)) => *n += 1,
                    None => list.push((e.kind.to_string(), 1)),
                }
                return;
            }
        };
        let lines = lines.unwrap_or_default();
        let target = match &mut self.block {
            Some((_, block)) => &mut block.lines,
            None => &mut self.lines,
        };
        if target.len() + lines.len() <= MAX_LINES {
            target.extend(lines);
        }
    }

    /// Numeric value of a group code; `None` if missing or unreadable.
    fn number(&mut self, e: &Entity, code: i32) -> Option<f64> {
        let text = e.text(code)?;
        self.parse(text)
    }

    fn parse(&mut self, text: &str) -> Option<f64> {
        match text.parse::<f64>() {
            Ok(v) if v.is_finite() => Some(v),
            _ => {
                self.out
                    .problems
                    .push(format!("Illegal value '{text}'in `"));
                None
            }
        }
    }

    /// Factor from file units to the units of the lines being read. Blocks
    /// are read as they are (their curves are divided at their own size):
    /// `origin` and `scale` apply to the references to them.
    fn scale(&self) -> f64 {
        if self.block.is_some() {
            1.0
        } else {
            self.options.scale
        }
    }

    fn place(&self, p: DVec2) -> DVec2 {
        if self.block.is_some() {
            p
        } else {
            (p - self.options.origin) * self.options.scale
        }
    }

    /// A position, moved to `origin` and scaled.
    fn point(&mut self, e: &Entity, x: i32, y: i32) -> Option<DVec2> {
        let p = DVec2::new(self.number(e, x)?, self.number(e, y)?);
        Some(self.place(p))
    }

    fn line(&mut self, e: &Entity) -> Option<Vec<Line>> {
        Some(vec![[self.point(e, 10, 20)?, self.point(e, 11, 21)?]])
    }

    fn polyline(&mut self, e: &Entity) -> Option<Vec<Line>> {
        let mut points: Vec<DVec2> = Vec::new();
        let mut x = None;
        for &(code, text) in &e.values {
            match code {
                10 => x = Some(self.parse(text)?),
                20 => {
                    let p = DVec2::new(x.take()?, self.parse(text)?);
                    points.push(self.place(p));
                }
                _ => {}
            }
        }
        let mut lines: Vec<Line> = points.array_windows::<2>().copied().collect();
        let closed = self
            .number(e, 70)
            .is_some_and(|flags| flags as i64 & 1 != 0);
        if closed && points.len() > 2 {
            lines.push([points[points.len() - 1], points[0]]);
        }
        Some(lines)
    }

    fn circle(&mut self, e: &Entity) -> Option<Vec<Line>> {
        let center = self.point(e, 10, 20)?;
        let r = self.number(e, 40)? * self.scale();
        let n = fragments(r, &self.options.tessellation);
        Some(chain(n, |i| {
            let a = 360.0 * f64::from(i % n) / f64::from(n);
            center + r * DVec2::new(cos_degrees(a), sin_degrees(a))
        }))
    }

    fn arc(&mut self, e: &Entity) -> Option<Vec<Line>> {
        let center = self.point(e, 10, 20)?;
        let r = self.number(e, 40)? * self.scale();
        let mut start = self.number(e, 50)?;
        let stop = self.number(e, 51)?;
        // Beyond this, subtracting turns may never end.
        if start.abs() > 1e6 || stop.abs() > 1e6 {
            return None;
        }
        while start > stop {
            start -= 360.0;
        }
        let sweep = stop - start;
        let n = f64::from(fragments(r, &self.options.tessellation)) * sweep / 360.0;
        let n = clamp_count(n.ceil()).max(1);
        Some(chain(n, |i| {
            let a = start + sweep * f64::from(i) / f64::from(n);
            center + r * DVec2::new(cos_degrees(a), sin_degrees(a))
        }))
    }

    fn ellipse(&mut self, e: &Entity) -> Option<Vec<Line>> {
        use std::f64::consts::TAU;
        let center = self.point(e, 10, 20)?;
        let major = DVec2::new(self.number(e, 11)?, self.number(e, 21)?) * self.scale();
        let minor = major.perp() * self.number(e, 40)?;
        let (mut start, stop) = (self.number(e, 41)?, self.number(e, 42)?);
        if start.abs() > 1e6 || stop.abs() > 1e6 {
            return None;
        }
        while start > stop {
            start -= TAU;
        }
        let sweep = stop - start;
        let n = f64::from(fragments(major.length(), &self.options.tessellation)) * sweep / TAU;
        let n = clamp_count(n.ceil()).max(1);
        Some(chain(n, |i| {
            let a = start + sweep * f64::from(i) / f64::from(n);
            center + major * a.cos() + minor * a.sin()
        }))
    }

    /// The lines of a block, scaled, rotated and moved. Rows and columns of
    /// repeated references (codes 70, 71) are ignored, like OpenSCAD does.
    fn insert(&mut self, e: &Entity) -> Option<Vec<Line>> {
        let at = self.point(e, 10, 20)?;
        let sx = self.number(e, 41).unwrap_or(1.0);
        let sy = self.number(e, 42).unwrap_or(1.0);
        let angle = self.number(e, 50).unwrap_or(0.0);
        let size = DVec2::new(sx, sy) * self.scale();
        let block = self.blocks.get(e.text(2)?)?;
        let (c, s) = (cos_degrees(angle), sin_degrees(angle));
        let place = |p: DVec2| {
            let p = (p - block.base) * size;
            at + DVec2::new(c * p.x - s * p.y, s * p.x + c * p.y)
        };
        let mut grid = Grid::default();
        Some(
            block
                .lines
                .iter()
                .map(|line| line.map(|p| place(grid.snap(p).point())))
                .collect(),
        )
    }
}

/// `n` segments through the points `at(0)` … `at(n)`.
fn chain(n: u32, at: impl Fn(u32) -> DVec2) -> Vec<Line> {
    (0..n).map(|i| [at(i), at(i + 1)]).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Cell(i64, i64);

impl Cell {
    fn point(self) -> DVec2 {
        DVec2::new(self.0 as f64 / GRID, self.1 as f64 / GRID)
    }
}

/// Points already seen, by grid cell.
#[derive(Default)]
struct Grid(std::collections::HashSet<Cell>);

impl Grid {
    /// The cell of `p`, or an occupied cell next to it.
    fn snap(&mut self, p: DVec2) -> Cell {
        let cell = Cell((p.x * GRID).round() as i64, (p.y * GRID).round() as i64);
        if self.0.contains(&cell) {
            return cell;
        }
        for dx in -1..=1 {
            for dy in -1..=1 {
                let near = Cell(cell.0.saturating_add(dx), cell.1.saturating_add(dy));
                if self.0.contains(&near) {
                    return near;
                }
            }
        }
        self.0.insert(cell);
        cell
    }
}

/// Chains segments into outlines: first the open chains, starting where a
/// single segment ends (they get closed by a straight line), then the
/// loops. A chain takes the first unused segment at every junction.
///
/// Where more than two segments meet OpenSCAD does not always choose the
/// same way (its rule is not known); drawings made of separate outlines
/// come out identical.
fn outlines(mut ends: Vec<[Cell; 2]>) -> Vec<Vec<DVec2>> {
    ends.retain(|[a, b]| a != b);
    let mut at: HashMap<Cell, Vec<usize>> = HashMap::new();
    for (i, line) in ends.iter().enumerate() {
        for cell in line {
            at.entry(*cell).or_default().push(i);
        }
    }
    let mut used = vec![false; ends.len()];
    // Follows unused segments from `start`, beginning with segment `first`.
    let follow = |used: &mut [bool], first: usize, start: Cell, loops: bool| {
        let mut path = vec![start];
        let mut next = Some(first);
        while let Some(i) = next {
            used[i] = true;
            let here = path[path.len() - 1];
            let [a, b] = ends[i];
            let there = if a == here { b } else { a };
            if there == start {
                return (path, true);
            }
            // Back on the path at a junction: only the loop is kept.
            if loops
                && at[&there].len() > 2
                && let Some(at) = path.iter().position(|&p| p == there)
            {
                return (path.split_off(at), true);
            }
            path.push(there);
            next = at[&there].iter().copied().find(|&j| !used[j]);
        }
        (path, false)
    };
    let mut out: Vec<Vec<Cell>> = Vec::new();
    for i in 0..ends.len() {
        for end in ends[i] {
            if !used[i] && at[&end].len() == 1 {
                out.push(follow(&mut used, i, end, false).0);
            }
        }
    }
    for i in 0..ends.len() {
        if !used[i] {
            let (path, closed) = follow(&mut used, i, ends[i][0], true);
            if closed {
                out.push(path);
            }
        }
    }
    out.iter()
        .filter(|path| path.len() >= 3)
        .map(|path| path.iter().map(|c| c.point()).collect())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entity(kind: &str, values: &[(i32, &str)]) -> String {
        let mut out = format!("0\n{kind}\n");
        for (code, value) in values {
            out += &format!("{code}\n{value}\n");
        }
        out
    }

    fn line(a: [&str; 2], b: [&str; 2]) -> String {
        entity("LINE", &[(10, a[0]), (20, a[1]), (11, b[0]), (21, b[1])])
    }

    fn open(body: &str, layer: Option<&str>, scale: f64) -> Dxf {
        let text = format!("0\nSECTION\n2\nENTITIES\n{body}0\nENDSEC\n0\nEOF\n");
        let options = DxfOptions {
            layer,
            origin: DVec2::ZERO,
            scale,
            tessellation: Segments::default(),
        };
        read(&text, &options)
    }

    #[test]
    fn lines_in_any_order_and_direction_make_an_outline() {
        let body = line(["0", "0"], ["4", "0"])
            + &line(["4", "3"], ["0", "0"])
            // Off by less than a grid step: still joined.
            + &line(["4.0004", "0"], ["4", "3"]);
        let dxf = open(&body, None, 1.0);
        assert_eq!(dxf.contours.len(), 1);
        assert_eq!(dxf.contours[0].len(), 3);
        assert_eq!(dxf.bounds, Some((DVec2::ZERO, DVec2::new(4.0, 3.0))));
    }

    #[test]
    fn layers_and_unsupported_entities() {
        let circle = |layer| entity("CIRCLE", &[(8, layer), (10, "0"), (20, "0"), (40, "5")]);
        let body = circle("a") + &circle("b") + &entity("TEXT", &[(8, "a"), (1, "hi")]);
        assert_eq!(open(&body, None, 1.0).contours.len(), 2);
        let only = open(&body, Some("b"), 1.0);
        assert_eq!(only.contours.len(), 1);
        assert_eq!(open(&body, None, 1.0).unsupported, [("TEXT".into(), 1)]);
    }

    #[test]
    fn blocks_are_scaled_where_they_are_inserted() {
        let block = "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nB\n10\n1\n20\n0\n".to_string()
            + &line(["1", "0"], ["3", "0"])
            + &line(["3", "0"], ["1", "2"])
            + &line(["1", "2"], ["1", "0"])
            + "0\nENDBLK\n0\nENDSEC\n";
        let insert = entity("INSERT", &[(2, "B"), (10, "5"), (20, "0"), (41, "3")]);
        let options = DxfOptions {
            layer: None,
            origin: DVec2::new(5.0, 0.0),
            scale: 10.0,
            tessellation: Segments::default(),
        };
        let text = format!("{block}0\nSECTION\n2\nENTITIES\n{insert}0\nENDSEC\n0\nEOF\n");
        let bounds = read(&text, &options).bounds;
        assert_eq!(bounds, Some((DVec2::ZERO, DVec2::new(60.0, 20.0))));
    }

    #[test]
    fn malformed_files_do_not_panic() {
        for text in [
            "",
            "0",
            "hello\nworld\n",
            "0\nLINE\n10\nabc\n",
            "0\nENDBLK\n0\nINSERT\n2\nX\n",
            "0\nARC\n8\n0\n10\n0\n20\n0\n40\n1\n50\n1e300\n51\n0\n",
        ] {
            let options = DxfOptions {
                layer: None,
                origin: DVec2::ZERO,
                scale: 1.0,
                tessellation: Segments::default(),
            };
            assert!(read(text, &options).contours.is_empty(), "{text:?}");
        }
        // A block that inserts itself.
        let text = "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nB\n0\nINSERT\n2\nB\n10\n1\n20\n1\n0\nENDBLK\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nINSERT\n2\nB\n10\n0\n20\n0\n0\nENDSEC\n0\nEOF\n";
        assert!(
            read(
                text,
                &DxfOptions {
                    layer: None,
                    origin: DVec2::ZERO,
                    scale: 1.0,
                    tessellation: Segments::default(),
                },
            )
            .contours
            .is_empty()
        );
    }
}
