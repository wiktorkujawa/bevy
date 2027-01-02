//! Viewport orientation gizmo (corner axis widget for a camera view).

use bevy_ecs::{component::Component, reflect::ReflectComponent};
use bevy_math::Vec3;
use bevy_reflect::{std_traits::ReflectDefault, Reflect};

/// Marker for a camera that should show a viewport orientation gizmo.
///
/// Add this to each [`bevy_camera::Camera3d`] that should get a corner widget.
/// In split-screen setups, mark every view camera.
///
/// The render plugin draws camera-facing axis buttons and positive axis shafts
/// in an overlay pass, pinned to the top-right of that view.
/// Clicking an axis handle aligns that camera to look along the clicked axis.
/// Clicking the same axis again while that view is already aligned flips to the opposite side.
/// Hovering a positive handle turns its label white. Hovering a negative handle shows a white
/// `-X`, `-Y`, or `-Z` label.
///
/// Axis clicks orbit around [`ViewportGizmoPivot`] when that component is present.
/// Otherwise they use a [`crate::transform_gizmo::TransformGizmoFocus`] target, or a point
/// ahead of the camera.
///
/// Hover and click use picking. A blocking UI node over the widget consumes the pointer.
#[derive(Component, Debug, Default, Clone, Copy, Reflect)]
#[component(storage = "SparseSet")]
#[reflect(Component, Default)]
pub struct ViewportGizmo;

/// World-space point a [`ViewportGizmo`] camera orbits around when an axis handle is clicked.
///
/// Set this on orbit cameras so axis views keep the current subject framed.
/// If it is missing, the gizmo uses [`crate::transform_gizmo::TransformGizmoFocus`], then a
/// point ahead of the camera.
#[derive(Component, Debug, Clone, Copy, Reflect)]
#[reflect(Component)]
pub struct ViewportGizmoPivot {
    /// Orbit center in world space.
    pub point: Vec3,
}

impl ViewportGizmoPivot {
    /// Creates a pivot at `point`.
    pub const fn new(point: Vec3) -> Self {
        Self { point }
    }
}
