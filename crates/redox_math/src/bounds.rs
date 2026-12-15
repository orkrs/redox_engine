use crate::matrix::Mat4;
use crate::vector::Vec3;

/// An axis-aligned bounding box defined by its minimum and maximum corners.
///
/// The box is considered to be closed (includes points exactly on its faces).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    /// The minimum corner (x, y, z).
    pub min: Vec3,
    /// The maximum corner (x, y, z).
    pub max: Vec3,
}

impl Aabb {
    /// Creates an AABB from a center point and half‑extents.
    ///
    /// # Arguments
    /// * `center` - The geometric center of the box.
    /// * `half_extents` - The distances from the center to each face.
    ///
    /// # Example
    /// ```
    /// # use redox_math::{Vec3, Aabb};
    /// let aabb = Aabb::from_center_size(Vec3::ZERO, Vec3::splat(2.0));
    /// assert_eq!(aabb.size(), Vec3::splat(4.0));
    /// ```
    pub fn from_center_size(center: Vec3, half_extents: Vec3) -> Self {
        Self {
            min: center - half_extents,
            max: center + half_extents,
        }
    }

    /// Creates an empty (invalid) AABB.
    ///
    /// The minimum corner is set to positive infinity and the maximum to
    /// negative infinity, so that any call to [`expand`](Self::expand) will
    /// produce a valid box containing at least that point.
    ///
    /// Contract for empty boxes: [`transform`](Self::transform) preserves
    /// emptiness (no NaN), [`contains_point`](Self::contains_point) is always
    /// false, and frustum intersection treats them as intersecting nothing.
    /// `center`/`half_extents`/`size` on an empty box are meaningless
    /// (infinities/NaN) — check [`is_empty`](Self::is_empty) first.
    pub fn empty() -> Self {
        Self {
            min: Vec3::splat(f32::INFINITY),
            max: Vec3::splat(f32::NEG_INFINITY),
        }
    }

    /// Whether the box is empty (any axis has `min > max`, as produced by
    /// [`empty`](Self::empty)).
    pub fn is_empty(&self) -> bool {
        self.min.x > self.max.x || self.min.y > self.max.y || self.min.z > self.max.z
    }

    /// Returns the center of the AABB.
    ///
    /// # Example
    /// ```
    /// # use redox_math::{Vec3, Aabb};
    /// let aabb = Aabb::from_center_size(Vec3::new(1.0, 2.0, 3.0), Vec3::splat(1.0));
    /// assert_eq!(aabb.center(), Vec3::new(1.0, 2.0, 3.0));
    /// ```
    #[inline]
    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    /// Returns the half‑extents of the AABB (distance from center to each face).
    #[inline]
    pub fn half_extents(&self) -> Vec3 {
        (self.max - self.min) * 0.5
    }

    /// Returns the total size (width, height, depth) of the AABB.
    #[inline]
    pub fn size(&self) -> Vec3 {
        self.max - self.min
    }

    /// Transforms this AABB by a 4×4 matrix and returns a new axis‑aligned
    /// bounding box that tightly encloses the transformed box.
    ///
    /// Uses Arvo's method (center transformed + per-axis abs-dot extents):
    /// 3 matrix-vector products instead of the 8 corner transforms.
    ///
    /// The result is always axis‑aligned in the target space.
    ///
    /// An empty box ([`is_empty`](Self::is_empty)) transforms to itself:
    /// running the Arvo math on ±∞ bounds would otherwise manufacture NaN
    /// extents that then poison culling downstream.
    pub fn transform(&self, matrix: Mat4) -> Self {
        if self.is_empty() {
            return *self;
        }
        let center = self.center();
        let he = self.half_extents();

        let new_center = matrix.transform_point3(center);

        // |M_ij| * extent_j summed over j, ignoring translation column.
        let m = matrix.to_cols_array_2d();
        let new_he = Vec3::new(
            m[0][0].abs() * he.x + m[1][0].abs() * he.y + m[2][0].abs() * he.z,
            m[0][1].abs() * he.x + m[1][1].abs() * he.y + m[2][1].abs() * he.z,
            m[0][2].abs() * he.x + m[1][2].abs() * he.y + m[2][2].abs() * he.z,
        );

        Self::from_center_size(new_center, new_he)
    }

    /// Expands the AABB to include the given point.
    ///
    /// Returns a new AABB that is the union of the current box and the point.
    pub fn expand(&self, point: Vec3) -> Self {
        Self {
            min: self.min.min(point),
            max: self.max.max(point),
        }
    }

    /// Checks whether the AABB contains a given point.
    ///
    /// Points exactly on the faces are considered inside.
    pub fn contains_point(&self, point: Vec3) -> bool {
        point.x >= self.min.x
            && point.x <= self.max.x
            && point.y >= self.min.y
            && point.y <= self.max.y
            && point.z >= self.min.z
            && point.z <= self.max.z
    }
}

/// A sphere defined by a center and a radius.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sphere {
    /// The center of the sphere.
    pub center: Vec3,
    /// The radius of the sphere.
    pub radius: f32,
}

impl Sphere {
    /// Creates a new sphere from a center and a radius.
    ///
    /// # Arguments
    /// * `center` - The center point.
    /// * `radius` - The radius (must be non‑negative for meaningful geometry).
    pub fn new(center: Vec3, radius: f32) -> Self {
        Self { center, radius }
    }

    /// Tests if this sphere intersects another sphere.
    ///
    /// Two spheres intersect if the distance between their centers is less than
    /// or equal to the sum of their radii.
    pub fn intersects(&self, other: &Sphere) -> bool {
        let distance_squared = self.center.distance_squared(other.center);
        let radius_sum = self.radius + other.radius;
        distance_squared <= radius_sum * radius_sum
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Quat;

    #[test]
    fn empty_aabb_survives_transform_without_nan() {
        let empty = Aabb::empty();
        assert!(empty.is_empty());
        let rotated = empty.transform(Mat4::from_rotation_translation(
            Quat::from_axis_angle(Vec3::Y, 0.7),
            Vec3::new(3.0, -1.0, 2.0),
        ));
        assert!(rotated.is_empty(), "empty must stay empty, got {rotated:?}");
        assert!(
            !rotated.min.x.is_nan() && !rotated.max.x.is_nan(),
            "transform must not manufacture NaN from infinities: {rotated:?}"
        );
        assert!(!empty.contains_point(Vec3::ZERO));
    }

    #[test]
    fn valid_aabb_transform_rotates_extents() {
        let aabb = Aabb::from_center_size(Vec3::new(1.0, 2.0, 3.0), Vec3::new(1.0, 2.0, 3.0));
        let turned =
            aabb.transform(Mat4::from_rotation_translation(
                Quat::from_axis_angle(Vec3::Z, std::f32::consts::FRAC_PI_2),
                Vec3::new(10.0, 0.0, 0.0),
            ));
        // Center (1,2,3) rotated 90° about Z -> (-2,1,3), + (10,0,0) = (8,1,3);
        // half extents (1,2,3) swap x/y -> (2,1,3).
        let eps = 1e-5;
        assert!((turned.center().x - 8.0).abs() < eps, "center {turned:?}");
        assert!((turned.center().y - 1.0).abs() < eps, "center {turned:?}");
        assert!((turned.center().z - 3.0).abs() < eps, "center {turned:?}");
        assert!((turned.half_extents().x - 2.0).abs() < eps, "extents {turned:?}");
        assert!((turned.half_extents().y - 1.0).abs() < eps, "extents {turned:?}");
    }

    #[test]
    fn empty_aabb_intersects_no_frustum() {
        let proj = crate::matrix::perspective(1.2, 1.0, 0.1, 100.0);
        let frustum = crate::frustum::Frustum::from_view_projection(proj);
        assert!(!frustum.intersects_aabb(&Aabb::empty()));
    }
}
