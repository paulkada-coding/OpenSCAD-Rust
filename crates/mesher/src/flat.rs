//! Which object each part of a 2D result comes from. Clipper does not follow
//! that through its operations, so every 2D object keeps its own region, and
//! the triangles that fill the result are looked up in them.

use geometry::Mesh;
use geometry::glam::DVec2;
use geometry::instance::Instance;

use crate::planar::{Planar, signed_area};

/// A 2D object of the result.
#[derive(Debug)]
pub struct Piece {
    /// Index into the list of instances.
    pub instance: u32,
    /// What it covers, before the placement of the instance.
    pub region: Planar,
}

/// The instance each triangle of `fill` belongs to: the smallest object that
/// has its center, `u32::MAX` when there is none. Objects that are taken away
/// have no triangles.
pub fn owners(fill: &Mesh, pieces: &[Piece], instances: &[Instance]) -> Vec<u32> {
    let mut areas: Vec<Area> = pieces
        .iter()
        .filter_map(|piece| {
            let instance = instances.get(piece.instance as usize)?;
            if instance.subtracted {
                return None;
            }
            let mut region = piece.region.clone();
            region.transform(&instance.placement);
            (!region.is_empty()).then(|| Area::new(piece.instance, &region))
        })
        .collect();
    if let [only] = areas.as_slice() {
        return vec![only.instance; fill.triangles.len()];
    }
    // Stable: among equal objects, the first one written.
    areas.sort_by(|a, b| a.size.total_cmp(&b.size));
    fill.triangles()
        .map(|[a, b, c]| {
            let center = ((a + b + c) / 3.0).truncate();
            areas
                .iter()
                .find(|area| area.contains(center))
                // Rounding, in a triangle without a width.
                .or_else(|| areas.iter().find(|area| area.is_near(center)))
                .map_or(u32::MAX, |area| area.instance)
        })
        .collect()
}

/// A region, with its sides sorted for fast lookups.
struct Area {
    instance: u32,
    min: DVec2,
    max: DVec2,
    size: f64,
    /// The sides that cross each of these horizontal bands of equal height.
    bands: Vec<Vec<[DVec2; 2]>>,
}

impl Area {
    fn new(instance: u32, region: &Planar) -> Self {
        let (min, max) = region.bounds();
        let count: usize = region.contours.iter().map(Vec::len).sum();
        let mut area = Self {
            instance,
            min,
            max,
            size: region.contours.iter().map(|c| signed_area(c)).sum(),
            bands: vec![Vec::new(); (count as f64).sqrt().ceil().max(1.0) as usize],
        };
        for contour in &region.contours {
            let next = contour.iter().cycle().skip(1);
            for (&a, &b) in contour.iter().zip(next) {
                let (low, high) = (area.band(a.y.min(b.y)), area.band(a.y.max(b.y)));
                for band in &mut area.bands[low..=high] {
                    band.push([a, b]);
                }
            }
        }
        area
    }

    fn band(&self, y: f64) -> usize {
        let part = (y - self.min.y) / (self.max.y - self.min.y);
        // Not a number becomes the first one.
        ((part * self.bands.len() as f64) as usize).min(self.bands.len() - 1)
    }

    fn is_near(&self, p: DVec2) -> bool {
        p.cmpge(self.min).all() && p.cmple(self.max).all()
    }

    fn contains(&self, p: DVec2) -> bool {
        if !self.is_near(p) {
            return false;
        }
        let crossed = self.bands[self.band(p.y)]
            .iter()
            .filter(|[a, b]| {
                (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y)
            })
            .count();
        crossed % 2 == 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_in_a_region_with_a_hole() {
        let ring = |r: f64, count: usize| -> Vec<DVec2> {
            (0..count)
                .map(|i| DVec2::from_angle(std::f64::consts::TAU * i as f64 / count as f64) * r)
                .collect()
        };
        let mut hole = ring(3.0, 40);
        hole.reverse();
        let area = Area::new(0, &Planar::new(vec![ring(10.0, 200), hole]));
        for i in 0..100 {
            let at = |r: f64| DVec2::from_angle(f64::from(i) * 0.37) * r;
            assert!(area.contains(at(6.0)));
            assert!(area.contains(at(9.9)));
            assert!(!area.contains(at(2.5)));
            assert!(!area.contains(at(10.1)));
        }
    }
}
