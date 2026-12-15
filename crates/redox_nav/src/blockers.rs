//! Temporary blockers: volumes that make the polygons under them unwalkable until removed.
//!
//! The first version does not carve the baked tiles. A polygon is left out of the mesh when its
//! centre lies inside the blocker's footprint and within its height range, so the mesh is
//! rebuilt from the same tiles without re-baking. The result is coarse: a blocker is as sharp
//! as the polygons it covers.
//!
//! Adding or removing a blocker reinstalls only the tiles whose vertex bounds intersect the
//! blocker's footprint bounds (a superset filter; the centre test still decides skipping), so
//! a local door blocker does not rebuild the whole world. With a tile budget set
//! ([`NavWorld::set_tile_budget`]) the reinstalls are queued and applied over several
//! [`NavWorld::tick_tile_cache`] calls instead.

use redox_math::Vec3;

use crate::data::{NavPolygon, NavTile};
use crate::error::NavError;
use crate::world::NavWorld;

/// Handle of a blocker added with [`NavWorld::add_blocker`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NavBlockerId(pub(crate) u32);

/// A footprint on the XZ plane with a height range.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Blocker {
    /// Footprint corners as (x, z), in order.
    pub(crate) footprint: Vec<[f32; 2]>,
    pub(crate) min_y: f32,
    pub(crate) max_y: f32,
    /// Footprint bounds on XZ, for finding the tiles a change can affect.
    pub(crate) min_xz: [f32; 2],
    pub(crate) max_xz: [f32; 2],
}

impl NavWorld {
    /// Marks the footprint (a polygon on the XZ plane) between `min_y` and `max_y` unwalkable.
    ///
    /// # Errors
    ///
    /// [`NavError::BadBlocker`] for a footprint with fewer than 3 corners, non-finite values,
    /// or `min_y > max_y`.
    pub fn add_blocker(
        &mut self,
        footprint: &[Vec3],
        min_y: f32,
        max_y: f32,
    ) -> Result<NavBlockerId, NavError> {
        let finite = min_y.is_finite() && max_y.is_finite() && min_y <= max_y;
        if footprint.len() < 3 || !finite || footprint.iter().any(|p| !p.is_finite()) {
            return Err(NavError::BadBlocker);
        }
        let id = NavBlockerId(self.next_blocker);
        self.next_blocker = self
            .next_blocker
            .checked_add(1)
            .ok_or_else(|| NavError::Backend("blocker ids are exhausted".into()))?;
        let footprint: Vec<[f32; 2]> = footprint.iter().map(|p| [p.x, p.z]).collect();
        let (min_xz, max_xz) = footprint_bounds(&footprint);
        let blocker = Blocker {
            footprint,
            min_y,
            max_y,
            min_xz,
            max_xz,
        };
        self.blockers.insert(id, blocker);
        let affected = self.tiles_affected_by(min_xz, max_xz, min_y, max_y);
        self.apply_tile_updates(affected);
        Ok(id)
    }

    /// Marks an oriented box footprint (`size.x` by `size.z`, rotated by `yaw` about Y,
    /// centred at `center`) unwalkable between `min_y` and `max_y`.
    ///
    /// # Errors
    ///
    /// [`NavError::BadBlocker`] for non-finite values, non-positive `size.x`/`size.z`, or
    /// `min_y > max_y`.
    pub fn add_box_blocker(
        &mut self,
        center: Vec3,
        size: Vec3,
        yaw: f32,
        min_y: f32,
        max_y: f32,
    ) -> Result<NavBlockerId, NavError> {
        if !(size.x.is_finite() && size.x > 0.0 && size.z.is_finite() && size.z > 0.0) {
            return Err(NavError::BadBlocker);
        }
        let (sin, cos) = yaw.sin_cos();
        let footprint: Vec<Vec3> = [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)]
            .iter()
            .map(|&(fx, fz)| {
                let (lx, lz) = (fx * size.x, fz * size.z);
                Vec3::new(
                    center.x + lx * cos - lz * sin,
                    0.0,
                    center.z + lx * sin + lz * cos,
                )
            })
            .collect();
        self.add_blocker(&footprint, min_y, max_y)
    }

    /// Marks a cylinder footprint (`radius` around `center`) unwalkable between `min_y` and
    /// `max_y`, approximated by a 12-gon.
    ///
    /// # Errors
    ///
    /// [`NavError::BadBlocker`] for a non-positive or non-finite radius (and the errors of
    /// [`NavWorld::add_blocker`]).
    pub fn add_cylinder_blocker(
        &mut self,
        center: Vec3,
        radius: f32,
        min_y: f32,
        max_y: f32,
    ) -> Result<NavBlockerId, NavError> {
        if !(radius.is_finite() && radius > 0.0) {
            return Err(NavError::BadBlocker);
        }
        let footprint: Vec<Vec3> = (0..12)
            .map(|i| {
                let angle = std::f32::consts::TAU * i as f32 / 12.0;
                Vec3::new(
                    center.x + radius * angle.cos(),
                    0.0,
                    center.z + radius * angle.sin(),
                )
            })
            .collect();
        self.add_blocker(&footprint, min_y, max_y)
    }

    /// Removes a blocker; returns whether it existed.
    pub fn remove_blocker(&mut self, id: NavBlockerId) -> bool {
        let Some(blocker) = self.blockers.remove(&id) else {
            return false;
        };
        let affected =
            self.tiles_affected_by(blocker.min_xz, blocker.max_xz, blocker.min_y, blocker.max_y);
        self.apply_tile_updates(affected);
        true
    }

    /// Tiles whose vertex bounds intersect the given XZ bounds and overlap the Y range, in
    /// coordinate order. A superset of the tiles whose polygons the blocker can cover.
    fn tiles_affected_by(
        &self,
        min_xz: [f32; 2],
        max_xz: [f32; 2],
        min_y: f32,
        max_y: f32,
    ) -> Vec<(i32, i32)> {
        self.tiles
            .iter()
            .filter_map(|(coord, tile)| {
                let (tmin, tmax, tminy, tmaxy) = Self::tile_aabb(tile)?;
                let hit = tmin[0] <= max_xz[0]
                    && min_xz[0] <= tmax[0]
                    && tmin[1] <= max_xz[1]
                    && min_xz[1] <= tmax[1]
                    && tminy <= max_y
                    && min_y <= tmaxy;
                hit.then_some(*coord)
            })
            .collect()
    }

    /// Whether a blocker covers the centre of `polygon` (its height range included).
    pub(crate) fn blocker_covers(&self, tile: &NavTile, polygon: &NavPolygon) -> bool {
        if self.blockers.is_empty() {
            return false;
        }
        let corners: Vec<Vec3> = polygon
            .indices
            .iter()
            .filter_map(|&i| tile.vertices.get(usize::from(i)))
            .map(|v| Vec3::from_array(*v))
            .collect();
        if corners.is_empty() {
            return false;
        }
        let centre = corners.iter().copied().sum::<Vec3>() / corners.len() as f32;
        self.blockers.values().any(|blocker| {
            centre.y >= blocker.min_y
                && centre.y <= blocker.max_y
                && inside_footprint([centre.x, centre.z], &blocker.footprint)
        })
    }
}

/// Min/max bounds of a footprint on the XZ plane.
fn footprint_bounds(footprint: &[[f32; 2]]) -> ([f32; 2], [f32; 2]) {
    let mut min = [f32::INFINITY, f32::INFINITY];
    let mut max = [f32::NEG_INFINITY, f32::NEG_INFINITY];
    for point in footprint {
        min[0] = min[0].min(point[0]);
        min[1] = min[1].min(point[1]);
        max[0] = max[0].max(point[0]);
        max[1] = max[1].max(point[1]);
    }
    (min, max)
}

/// Crossing-number test of a point against a polygon on the XZ plane.
fn inside_footprint(point: [f32; 2], footprint: &[[f32; 2]]) -> bool {
    let mut inside = false;
    let mut previous = footprint.len() - 1;
    for current in 0..footprint.len() {
        let [xi, zi] = footprint[current];
        let [xj, zj] = footprint[previous];
        let crosses = (zi > point[1]) != (zj > point[1]);
        if crosses && point[0] < (xj - xi) * (point[1] - zi) / (zj - zi) + xi {
            inside = !inside;
        }
        previous = current;
    }
    inside
}
