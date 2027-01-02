//! Viewport orientation gizmo (corner axis widget).
//!
//! For each camera marked with [`ViewportGizmo`], spawns a retained [`Gizmo`]
//! for the positive axis shafts and labels, plus camera-facing disc buttons,
//! and keeps the widget pinned in the view's top-right corner.
//!
//! Axis tips are projected orthographically onto the camera plane, so an axis
//! pointing at the camera collapses to the center of the widget.
//!
//! Left-clicking an axis handle aligns that camera to look along the clicked axis.
//! Clicking the same axis again while the camera is already aligned to it flips
//! to the opposite side.
//!
//! Hovering a positive handle turns its label white. Hovering a negative handle
//! shows a white `-X`, `-Y`, or `-Z` label; those handles stay unlabeled otherwise.
//!
//! Interaction uses picking pointer events. Hover and click are ignored when a
//! blocking UI node sits over the widget.

use bevy_app::{App, Plugin, PostUpdate, Startup, TransformGizmoRenderStep, Update};
use bevy_asset::{Assets, Handle};
#[cfg(feature = "bevy_picking")]
use bevy_camera::NormalizedRenderTarget;
use bevy_camera::{
    visibility::RenderLayers, Camera, Camera3d, ClearColorConfig, Hdr, Projection, RenderTarget,
};
use bevy_color::Color;
#[cfg(feature = "bevy_picking")]
use bevy_ecs::hierarchy::ChildOf;
use bevy_ecs::{
    bundle::Bundle,
    component::Component,
    entity::Entity,
    hierarchy::Children,
    query::{Has, With, Without},
    resource::Resource,
    schedule::{common_conditions::any_with_component, IntoScheduleConfigs},
    system::{Commands, Query, Res, ResMut},
};
use bevy_gizmos::{
    config::GizmoLineConfig,
    retained::Gizmo,
    transform_gizmo::{TransformGizmoFocus, COLOR_X, COLOR_Y, COLOR_Z},
    viewport_gizmo::{ViewportGizmo, ViewportGizmoPivot},
    GizmoAsset,
};
use bevy_material::AlphaMode;
#[cfg(feature = "bevy_picking")]
use bevy_math::Mat4;
use bevy_math::{Isometry3d, Quat, Vec2, Vec3};
use bevy_mesh::{Mesh, Mesh3d, MeshBuilder, Meshable};
use bevy_pbr::{MeshMaterial3d, StandardMaterial};
use bevy_shape::{Annulus, Circle};
use bevy_transform::{
    components::{GlobalTransform, Transform},
    systems::propagate_transforms_for,
    TransformSystems,
};
#[cfg(feature = "bevy_picking")]
use bevy_window::PrimaryWindow;

/// First private layer reserved for per-camera viewport orientation gizmos.
/// Layers 15–16 are used by the transform-gizmo overlay path.
const VIEWPORT_GIZMO_LAYER_BASE: usize = 20;

/// Distance in front of the camera used to place the widget on the view plane.
const AXIS_INDICATOR_DEPTH: f32 = 0.5;

/// Widget radius in logical pixels, measured from the axis origin to the far side of a handle.
const WIDGET_RADIUS_PX: f32 = 40.0;

/// Gap between the widget and the top-right corner, in logical pixels.
const WIDGET_MARGIN_PX: f32 = 12.0;

/// Local distance from the widget origin to the outer edge of an axis handle.
const WIDGET_LOCAL_EXTENT: f32 = 1.0 + AXIS_HANDLE_RADIUS;

/// Local radius of each axis button.
const AXIS_HANDLE_RADIUS: f32 = 0.28;

/// Local inner radius of a negative-axis button fill.
const AXIS_HANDLE_FILL_RADIUS: f32 = 0.20;

/// Local size of a positive-axis label.
const AXIS_LABEL_SIZE: f32 = 0.28;

/// Local size of a hovered negative-axis label. Two characters need a tighter fit.
const AXIS_NEGATIVE_LABEL_SIZE: f32 = 0.22;

/// Keeps every button disc in front of the axis shafts.
const AXIS_BUTTON_DEPTH_BIAS: f32 = 0.03;

/// Local depth span that separates axis tips facing toward or away from the camera.
/// Kept small so perspective does not pull the flat axis layout off the camera plane.
const AXIS_BUTTON_DEPTH_STEP: f32 = 0.025;

/// Extra local depth for a negative-axis fill, in front of its border ring.
const AXIS_HANDLE_CAMERA_BIAS: f32 = 0.02;

/// Places a label just in front of its own disc, without reaching a nearer button.
const AXIS_LABEL_DEPTH_BIAS: f32 = 0.01;

/// Extra screen-space padding around a projected button, in logical pixels.
#[cfg(feature = "bevy_picking")]
const AXIS_HANDLE_HIT_PADDING_PX: f32 = 4.0;

/// Forward alignment treated as an exact axis view when flipping to the opposite side.
#[cfg(feature = "bevy_picking")]
const AXIS_VIEW_ALIGN_DOT: f32 = 0.999;

/// Distance ahead of the camera used when no orbit pivot is available.
const DEFAULT_ORBIT_DISTANCE: f32 = 8.0;

/// Circle mesh tessellation for the axis buttons.
const AXIS_HANDLE_RESOLUTION: u32 = 32;

/// Negative-axis outer ring as a fraction of the axis color.
const NEGATIVE_OUTER_SHADE: f32 = 0.80;

/// Negative-axis inner fill as a fraction of the axis color.
const NEGATIVE_INNER_SHADE: f32 = 0.62;

/// Clickable axis tips. `axis` is the world-space tip direction.
const AXIS_HANDLES: [AxisHandle; 6] = [
    AxisHandle::positive(Vec3::X, "X"),
    AxisHandle::negative(Vec3::NEG_X, "-X"),
    AxisHandle::positive(Vec3::Y, "Y"),
    AxisHandle::negative(Vec3::NEG_Y, "-Y"),
    AxisHandle::positive(Vec3::Z, "Z"),
    AxisHandle::negative(Vec3::NEG_Z, "-Z"),
];

/// Spawns and syncs a top-right orientation gizmo for each [`ViewportGizmo`] camera.
pub struct ViewportGizmoRenderPlugin;

impl Plugin for ViewportGizmoRenderPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ViewportGizmoLayerAllocator>()
            .add_systems(Startup, init_viewport_gizmo_visuals)
            .add_systems(
                Update,
                (
                    cleanup_orphaned_viewport_gizmos
                        .run_if(any_with_component::<ViewportGizmoSpawned>),
                    spawn_viewport_gizmos_for_new_cameras
                        .run_if(any_with_component::<ViewportGizmo>),
                )
                    .chain(),
            )
            .add_systems(
                PostUpdate,
                (
                    sync_viewport_gizmo_overlay_cameras
                        .run_if(any_with_component::<ViewportGizmo>)
                        .after(TransformSystems::Propagate)
                        .before(bevy_render::camera::camera_system),
                    propagate_transforms_for::<With<ViewportGizmoOverlayCamera>>
                        .ambiguous_with_all()
                        .after(sync_viewport_gizmo_overlay_cameras)
                        .before(bevy_render::camera::camera_system),
                    (
                        sync_viewport_gizmos.run_if(any_with_component::<ViewportGizmo>),
                        propagate_transforms_for::<With<ViewportGizmoPart>>.ambiguous_with_all(),
                    )
                        .chain()
                        .after(TransformSystems::Propagate)
                        .after(bevy_render::camera::camera_system)
                        .before(TransformGizmoRenderStep),
                ),
            );

        #[cfg(feature = "bevy_picking")]
        {
            app.add_systems(
                Update,
                align_viewport_gizmo_camera_on_axis_click
                    .after(spawn_viewport_gizmos_for_new_cameras)
                    .run_if(any_with_component::<ViewportGizmo>)
                    .run_if(
                        bevy_ecs::schedule::common_conditions::resource_exists::<
                            bevy_ecs::message::Messages<bevy_picking::events::PointerPress>,
                        >,
                    )
                    .run_if(
                        bevy_ecs::schedule::common_conditions::resource_exists::<
                            bevy_picking::hover::HoverMap,
                        >,
                    ),
            )
            .add_systems(PostUpdate, viewport_gizmo_hover_system());
        }
    }
}

#[cfg(feature = "bevy_picking")]
fn viewport_gizmo_hover_system() -> impl IntoScheduleConfigs<bevy_ecs::system::ScheduleSystem, ()> {
    let system = update_viewport_gizmo_hover
        .run_if(any_with_component::<ViewportGizmo>)
        .run_if(
            bevy_ecs::schedule::common_conditions::resource_exists::<bevy_picking::hover::HoverMap>,
        )
        .after(propagate_transforms_for::<With<ViewportGizmoPart>>)
        .after(TransformSystems::Propagate)
        .after(bevy_render::camera::camera_system)
        .before(TransformGizmoRenderStep);

    // `ViewportNode` is written in `UiSystems::PostLayout` when pane sizes change.
    #[cfg(feature = "bevy_ui")]
    let system = system.after(bevy_ui::UiSystems::PostLayout);

    system
}

/// Shared meshes and unlit materials for the camera-facing axis buttons.
#[derive(Resource)]
struct ViewportGizmoVisuals {
    positive_mesh: Handle<Mesh>,
    negative_fill_mesh: Handle<Mesh>,
    negative_border_mesh: Handle<Mesh>,
    positive_materials: [Handle<StandardMaterial>; 3],
    negative_fill_materials: [Handle<StandardMaterial>; 3],
    border_materials: [Handle<StandardMaterial>; 3],
}

/// Allocates a reusable [`RenderLayers`] bit per viewport orientation gizmo.
#[derive(Resource)]
struct ViewportGizmoLayerAllocator {
    next: usize,
    free: Vec<usize>,
}

impl Default for ViewportGizmoLayerAllocator {
    fn default() -> Self {
        Self {
            next: VIEWPORT_GIZMO_LAYER_BASE,
            free: Vec::new(),
        }
    }
}

impl ViewportGizmoLayerAllocator {
    fn alloc(&mut self) -> usize {
        self.free.pop().unwrap_or_else(|| {
            let layer = self.next;
            self.next += 1;
            layer
        })
    }

    fn free(&mut self, layer: usize) {
        self.free.push(layer);
    }
}

/// Marks the retained gizmo root, overlay camera, and button meshes for transform propagation.
#[derive(Component)]
struct ViewportGizmoPart;

/// Overlay camera that draws one orientation gizmo on top of its view.
#[derive(Component)]
struct ViewportGizmoOverlayCamera;

/// Retained axis indicator belonging to a view camera.
#[derive(Component)]
struct ViewportGizmoIndicator {
    view_camera: Entity,
    overlay_camera: Entity,
    layer: usize,
    lines: Handle<GizmoAsset>,
    labels: Handle<GizmoAsset>,
    last_line_rotation: Option<Quat>,
    last_label_rotation: Option<Quat>,
    last_hovered: Option<Vec3>,
    orbit_pivot: Vec3,
    orbit_distance: f32,
}

/// Camera-facing button disc belonging to an orientation gizmo.
#[derive(Component)]
struct ViewportGizmoButton {
    /// World-space axis this button represents.
    axis: Vec3,
    toward_camera: f32,
}

/// Marks that a view camera already has its orientation gizmo spawned.
#[derive(Component)]
struct ViewportGizmoSpawned {
    indicator: Entity,
}

/// One of the six axis tips that can be clicked.
#[derive(Clone, Copy)]
struct AxisHandle {
    axis: Vec3,
    label: &'static str,
    positive: bool,
}

impl AxisHandle {
    const fn positive(axis: Vec3, label: &'static str) -> Self {
        Self {
            axis,
            label,
            positive: true,
        }
    }

    const fn negative(axis: Vec3, label: &'static str) -> Self {
        Self {
            axis,
            label,
            positive: false,
        }
    }

    fn color_index(self) -> usize {
        if self.axis.x.abs() > 0.5 {
            0
        } else if self.axis.y.abs() > 0.5 {
            1
        } else {
            2
        }
    }

    /// Camera forward after this handle is clicked.
    ///
    /// The clicked handle ends up facing the camera. If the camera already looks
    /// along that axis view, the opposite side is chosen instead.
    #[cfg(feature = "bevy_picking")]
    fn view_direction(self, current_forward: Vec3) -> Vec3 {
        let direction = -self.axis;
        if current_forward.dot(direction) >= AXIS_VIEW_ALIGN_DOT {
            -direction
        } else {
            direction
        }
    }
}

fn init_viewport_gizmo_visuals(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let colors = [COLOR_X, COLOR_Y, COLOR_Z];
    commands.insert_resource(ViewportGizmoVisuals {
        positive_mesh: meshes.add(
            Circle::new(AXIS_HANDLE_RADIUS)
                .mesh()
                .resolution(AXIS_HANDLE_RESOLUTION)
                .build(),
        ),
        negative_fill_mesh: meshes.add(
            Circle::new(AXIS_HANDLE_FILL_RADIUS)
                .mesh()
                .resolution(AXIS_HANDLE_RESOLUTION)
                .build(),
        ),
        negative_border_mesh: meshes.add(
            Annulus::new(AXIS_HANDLE_FILL_RADIUS, AXIS_HANDLE_RADIUS)
                .mesh()
                .resolution(AXIS_HANDLE_RESOLUTION)
                .build(),
        ),
        positive_materials: colors.map(|color| materials.add(button_material(color))),
        negative_fill_materials: colors
            .map(|color| materials.add(button_material(shade(color, NEGATIVE_INNER_SHADE)))),
        border_materials: colors
            .map(|color| materials.add(button_material(shade(color, NEGATIVE_OUTER_SHADE)))),
    });
}

/// Scales an axis color by a percentage while keeping its hue.
fn shade(color: Color, factor: f32) -> Color {
    let srgba = color.to_srgba();
    Color::srgba(
        srgba.red * factor,
        srgba.green * factor,
        srgba.blue * factor,
        1.0,
    )
}

fn button_material(color: Color) -> StandardMaterial {
    StandardMaterial {
        base_color: color.with_alpha(1.0),
        alpha_mode: AlphaMode::Opaque,
        unlit: true,
        cull_mode: None,
        ..Default::default()
    }
}

/// World axis mapped onto the indicator's camera plane.
///
/// Local `X`/`Y` follow the view, so an axis pointing at the camera collapses
/// to the origin.
fn axis_plane_local(camera_rotation: Quat, axis: Vec3) -> Vec2 {
    let camera_axis = camera_rotation.inverse() * axis;
    Vec2::new(camera_axis.x, camera_axis.y)
}

/// Local depth of an axis tip. Positive values face the camera.
fn axis_depth(camera_rotation: Quat, axis: Vec3) -> f32 {
    (camera_rotation.inverse() * axis).z * AXIS_BUTTON_DEPTH_STEP
}

fn axis_tip_local(camera_rotation: Quat, axis: Vec3, toward_camera: f32) -> Vec3 {
    let plane = axis_plane_local(camera_rotation, axis);
    Vec3::new(
        plane.x,
        plane.y,
        AXIS_BUTTON_DEPTH_BIAS + axis_depth(camera_rotation, axis) + toward_camera,
    )
}

fn write_orientation_lines(asset: &mut GizmoAsset, camera_rotation: Quat) {
    asset.clear();

    let axis_end = 1.0 - AXIS_HANDLE_RADIUS;
    for (axis, color) in [(Vec3::X, COLOR_X), (Vec3::Y, COLOR_Y), (Vec3::Z, COLOR_Z)] {
        let plane = axis_plane_local(camera_rotation, axis);
        let length = plane.length();
        let shaft = (length - AXIS_HANDLE_RADIUS).min(axis_end);
        if shaft <= AXIS_HANDLE_CAMERA_BIAS {
            continue;
        }
        asset.line(Vec3::ZERO, (plane / length * shaft).extend(0.0), color);
    }
}

fn axis_label_toward_camera(handle: AxisHandle) -> f32 {
    let disc = if handle.positive {
        0.0
    } else {
        AXIS_HANDLE_CAMERA_BIAS
    };
    disc + AXIS_LABEL_DEPTH_BIAS
}

fn write_orientation_labels(asset: &mut GizmoAsset, camera_rotation: Quat, hovered: Option<Vec3>) {
    asset.clear();

    for handle in AXIS_HANDLES {
        let is_hovered = hovered.is_some_and(|axis| axis.dot(handle.axis) > 0.99);
        if !handle.positive && !is_hovered {
            continue;
        }

        let tip = axis_tip_local(
            camera_rotation,
            handle.axis,
            axis_label_toward_camera(handle),
        );
        asset.text(
            Isometry3d::new(tip, Quat::IDENTITY),
            handle.label,
            if handle.positive {
                AXIS_LABEL_SIZE
            } else {
                AXIS_NEGATIVE_LABEL_SIZE
            },
            Vec2::ZERO,
            if is_hovered {
                Color::WHITE
            } else {
                Color::BLACK
            },
        );
    }
}

fn spawn_viewport_gizmos_for_new_cameras(
    mut commands: Commands,
    visuals: Option<Res<ViewportGizmoVisuals>>,
    mut layers: ResMut<ViewportGizmoLayerAllocator>,
    mut gizmo_assets: ResMut<Assets<GizmoAsset>>,
    cameras: Query<
        (
            Entity,
            &Camera,
            &RenderTarget,
            &GlobalTransform,
            &Projection,
            Has<Hdr>,
        ),
        (With<ViewportGizmo>, Without<ViewportGizmoSpawned>),
    >,
) {
    let Some(visuals) = visuals else {
        return;
    };

    for (view_camera, camera, render_target, cam_tf, projection, hdr) in &cameras {
        let layer = layers.alloc();
        let gizmo_layers = RenderLayers::layer(layer);

        let mut lines = GizmoAsset::default();
        write_orientation_lines(&mut lines, Quat::IDENTITY);
        let lines = gizmo_assets.add(lines);
        let mut labels = GizmoAsset::default();
        write_orientation_labels(&mut labels, Quat::IDENTITY, None);
        let labels = gizmo_assets.add(labels);

        let mut overlay = commands.spawn((
            Camera3d::default(),
            Camera {
                order: camera.order + 1,
                clear_color: ClearColorConfig::None,
                is_active: camera.is_active,
                viewport: camera.viewport.clone(),
                ..Default::default()
            },
            projection.clone(),
            render_target.clone(),
            cam_tf.compute_transform(),
            gizmo_layers.clone(),
            ViewportGizmoPart,
            ViewportGizmoOverlayCamera,
        ));
        if hdr {
            overlay.insert(Hdr);
        }
        let overlay_camera = overlay.id();

        let indicator = commands
            .spawn((
                Gizmo {
                    handle: lines.clone(),
                    line_config: GizmoLineConfig {
                        width: 2.5,
                        ..Default::default()
                    },
                    depth_bias: 0.0,
                },
                Transform::default(),
                gizmo_layers.clone(),
                ViewportGizmoPart,
                ViewportGizmoIndicator {
                    view_camera,
                    overlay_camera,
                    layer,
                    lines,
                    labels: labels.clone(),
                    last_line_rotation: None,
                    last_label_rotation: None,
                    last_hovered: None,
                    orbit_pivot: cam_tf.translation()
                        + cam_tf.forward().as_vec3() * DEFAULT_ORBIT_DISTANCE,
                    orbit_distance: DEFAULT_ORBIT_DISTANCE,
                },
            ))
            .with_children(|parent| {
                parent.spawn((
                    Gizmo {
                        handle: labels,
                        line_config: GizmoLineConfig {
                            width: 2.0,
                            ..Default::default()
                        },
                        // Depth-test letters against the button discs so a nearer
                        // handle hides the label behind it.
                        depth_bias: 0.0,
                    },
                    Transform::default(),
                    gizmo_layers.clone(),
                    ViewportGizmoPart,
                ));
                for handle in AXIS_HANDLES {
                    let index = handle.color_index();
                    if handle.positive {
                        parent.spawn(axis_button_bundle(
                            visuals.positive_mesh.clone(),
                            visuals.positive_materials[index].clone(),
                            handle,
                            gizmo_layers.clone(),
                            0.0,
                        ));
                    } else {
                        parent.spawn(axis_button_bundle(
                            visuals.negative_border_mesh.clone(),
                            visuals.border_materials[index].clone(),
                            handle,
                            gizmo_layers.clone(),
                            0.0,
                        ));
                        parent.spawn(axis_button_bundle(
                            visuals.negative_fill_mesh.clone(),
                            visuals.negative_fill_materials[index].clone(),
                            handle,
                            gizmo_layers.clone(),
                            AXIS_HANDLE_CAMERA_BIAS,
                        ));
                    }
                }
            })
            .id();

        commands
            .entity(view_camera)
            .insert(ViewportGizmoSpawned { indicator });
    }
}

fn axis_button_bundle(
    mesh: Handle<Mesh>,
    material: Handle<StandardMaterial>,
    handle: AxisHandle,
    layers: RenderLayers,
    toward_camera: f32,
) -> impl Bundle {
    (
        Mesh3d(mesh),
        MeshMaterial3d(material),
        Transform::from_translation(handle.axis),
        layers,
        ViewportGizmoPart,
        ViewportGizmoButton {
            axis: handle.axis,
            toward_camera,
        },
    )
}

fn cleanup_orphaned_viewport_gizmos(
    mut commands: Commands,
    mut layers: ResMut<ViewportGizmoLayerAllocator>,
    marked: Query<Entity, With<ViewportGizmo>>,
    spawned: Query<(Entity, &ViewportGizmoSpawned)>,
    indicators: Query<(Entity, &ViewportGizmoIndicator)>,
) {
    // Drop indicators whose view camera lost `ViewportGizmo` or was despawned.
    for (entity, indicator) in &indicators {
        if marked.get(indicator.view_camera).is_ok() {
            continue;
        }

        layers.free(indicator.layer);
        if let Ok(mut entity_commands) = commands.get_entity(indicator.overlay_camera) {
            entity_commands.despawn();
        }
        if let Ok(mut entity_commands) = commands.get_entity(indicator.view_camera) {
            entity_commands.remove::<ViewportGizmoSpawned>();
        }
        commands.entity(entity).despawn();
    }

    // Drop spawn markers if the indicator entity disappeared.
    for (camera, state) in &spawned {
        if indicators.get(state.indicator).is_err() {
            commands.entity(camera).remove::<ViewportGizmoSpawned>();
        }
    }
}

fn sync_viewport_gizmo_overlay_cameras(
    mut commands: Commands,
    cameras: Query<
        (
            &Camera,
            &GlobalTransform,
            &Projection,
            &RenderTarget,
            Has<Hdr>,
        ),
        (
            With<ViewportGizmo>,
            Without<ViewportGizmoIndicator>,
            Without<ViewportGizmoOverlayCamera>,
        ),
    >,
    indicators: Query<&ViewportGizmoIndicator>,
    mut overlays: Query<
        (
            &mut Camera,
            &mut Transform,
            &mut Projection,
            &mut RenderTarget,
            Has<Hdr>,
        ),
        (
            With<ViewportGizmoOverlayCamera>,
            Without<ViewportGizmoIndicator>,
            Without<ViewportGizmoButton>,
        ),
    >,
) {
    for indicator in &indicators {
        let Ok((camera, cam_tf, projection, render_target, hdr)) =
            cameras.get(indicator.view_camera)
        else {
            continue;
        };
        let Ok((
            mut overlay_camera,
            mut overlay_tf,
            mut overlay_proj,
            mut overlay_target,
            overlay_hdr,
        )) = overlays.get_mut(indicator.overlay_camera)
        else {
            continue;
        };

        overlay_camera.viewport = camera.viewport.clone();
        overlay_camera.order = camera.order + 1;
        overlay_camera.is_active = camera.is_active;
        overlay_camera.clear_color = ClearColorConfig::None;
        *overlay_tf = cam_tf.compute_transform();
        *overlay_proj = projection.clone();
        *overlay_target = render_target.clone();
        if hdr && !overlay_hdr {
            commands.entity(indicator.overlay_camera).insert(Hdr);
        } else if !hdr && overlay_hdr {
            commands.entity(indicator.overlay_camera).remove::<Hdr>();
        }
    }
}

fn sync_viewport_gizmos(
    cameras: Query<
        (&Camera, &GlobalTransform, Option<&ViewportGizmoPivot>),
        (
            With<ViewportGizmo>,
            Without<ViewportGizmoIndicator>,
            Without<ViewportGizmoOverlayCamera>,
        ),
    >,
    focuses: Query<&GlobalTransform, (With<TransformGizmoFocus>, Without<ViewportGizmo>)>,
    mut indicators: Query<(&mut ViewportGizmoIndicator, &mut Transform, &Children)>,
    mut buttons: Query<
        (&ViewportGizmoButton, &mut Transform),
        (
            Without<ViewportGizmoIndicator>,
            Without<ViewportGizmoOverlayCamera>,
        ),
    >,
    mut gizmo_assets: ResMut<Assets<GizmoAsset>>,
) {
    let focus_point = focuses.iter().next().map(GlobalTransform::translation);

    for (mut indicator, mut transform, children) in &mut indicators {
        let Ok((camera, cam_tf, pivot)) = cameras.get(indicator.view_camera) else {
            continue;
        };

        let Some(pose) = orientation_gizmo_pose(camera, cam_tf) else {
            continue;
        };
        *transform = pose;

        let camera_rotation = cam_tf.rotation();
        for child in children.iter() {
            let Ok((button, mut button_transform)) = buttons.get_mut(*child) else {
                continue;
            };
            *button_transform = Transform {
                translation: axis_tip_local(camera_rotation, button.axis, button.toward_camera),
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            };
        }

        let (orbit_pivot, orbit_distance) = resolve_orbit_pivot(
            cam_tf.translation(),
            cam_tf.forward().as_vec3(),
            pivot.map(|pivot| pivot.point),
            focus_point,
            indicator.orbit_distance,
        );
        indicator.orbit_pivot = orbit_pivot;
        indicator.orbit_distance = orbit_distance;

        if indicator.last_line_rotation != Some(camera_rotation) {
            if let Some(mut asset) = gizmo_assets.get_mut(&indicator.lines) {
                write_orientation_lines(&mut asset, camera_rotation);
            }
            if let Some(mut asset) = gizmo_assets.get_mut(&indicator.labels) {
                write_orientation_labels(&mut asset, camera_rotation, indicator.last_hovered);
            }
            indicator.last_line_rotation = Some(camera_rotation);
            indicator.last_label_rotation = Some(camera_rotation);
        }
    }
}

fn orientation_gizmo_pose(camera: &Camera, cam_tf: &GlobalTransform) -> Option<Transform> {
    let size = camera.logical_viewport_size()?;
    if size.x <= f32::EPSILON || size.y <= f32::EPSILON {
        return None;
    }
    let rect = camera.logical_viewport_rect()?;
    let radius_px = WIDGET_RADIUS_PX
        .min((size.x * 0.5 - WIDGET_MARGIN_PX).max(8.0))
        .min((size.y * 0.5 - WIDGET_MARGIN_PX).max(8.0));
    let center = Vec2::new(
        size.x - WIDGET_MARGIN_PX - radius_px,
        WIDGET_MARGIN_PX + radius_px,
    );
    let center_target = rect.min + center;
    let edge_target = center_target + Vec2::X * radius_px;

    let center_world = point_on_view_plane(camera, cam_tf, center_target)?;
    let edge_world = point_on_view_plane(camera, cam_tf, edge_target)?;
    let world_radius = center_world.distance(edge_world);
    if world_radius <= f32::EPSILON {
        return None;
    }

    Some(Transform {
        translation: center_world,
        rotation: cam_tf.rotation(),
        scale: Vec3::splat(world_radius / WIDGET_LOCAL_EXTENT),
    })
}

fn point_on_view_plane(
    camera: &Camera,
    cam_tf: &GlobalTransform,
    viewport_position: Vec2,
) -> Option<Vec3> {
    let ray = camera.viewport_to_world(cam_tf, viewport_position).ok()?;
    let forward = cam_tf.forward().as_vec3();
    let plane_point = cam_tf.translation() + forward * AXIS_INDICATOR_DEPTH;
    let denom = ray.direction.dot(forward);
    if denom.abs() <= f32::EPSILON {
        return None;
    }
    let distance = (plane_point - ray.origin).dot(forward) / denom;
    Some(ray.get_point(distance))
}

#[cfg(feature = "bevy_picking")]
fn update_viewport_gizmo_hover(
    pointers: Query<(
        &bevy_picking::pointer::PointerId,
        &bevy_picking::pointer::PointerLocation,
    )>,
    hover_map: Res<bevy_picking::hover::HoverMap>,
    primary_window: Query<Entity, With<PrimaryWindow>>,
    cameras: Query<
        (Entity, &Camera, &RenderTarget, &GlobalTransform),
        (
            With<ViewportGizmo>,
            Without<ViewportGizmoIndicator>,
            Without<ViewportGizmoOverlayCamera>,
        ),
    >,
    mut indicators: Query<(&mut ViewportGizmoIndicator, &GlobalTransform)>,
    mut gizmo_assets: ResMut<Assets<GizmoAsset>>,
    #[cfg(feature = "bevy_ui")] nodes: Query<(), With<bevy_ui::Node>>,
    #[cfg(feature = "bevy_ui")] viewports: Query<&bevy_ui::widget::ViewportNode>,
) {
    let primary = primary_window.iter().next();

    for (mut indicator, gizmo_tf) in &mut indicators {
        let camera_rotation = cameras
            .get(indicator.view_camera)
            .map(|(_, _, _, cam_tf)| cam_tf.rotation())
            .unwrap_or(Quat::IDENTITY);
        let hovered = cameras.get(indicator.view_camera).ok().and_then(
            |(camera_entity, camera, render_target, cam_tf)| {
                if !camera.is_active {
                    return None;
                }
                let (pointer_id, pointer) =
                    pointer_in_camera_target(camera, render_target, primary, &pointers)?;
                if pointer_blocked_by_ui(
                    &hover_map,
                    pointer_id,
                    camera_entity,
                    #[cfg(feature = "bevy_ui")]
                    &nodes,
                    #[cfg(feature = "bevy_ui")]
                    &viewports,
                ) {
                    return None;
                }
                hit_axis_handle(camera, cam_tf, gizmo_tf, pointer).map(|hit| hit.handle.axis)
            },
        );

        if indicator.last_hovered == hovered
            && indicator.last_label_rotation == Some(camera_rotation)
        {
            continue;
        }
        if let Some(mut asset) = gizmo_assets.get_mut(&indicator.labels) {
            write_orientation_labels(&mut asset, camera_rotation, hovered);
        }
        indicator.last_hovered = hovered;
        indicator.last_label_rotation = Some(camera_rotation);
    }
}

#[cfg(feature = "bevy_picking")]
fn align_viewport_gizmo_camera_on_axis_click(
    mut presses: bevy_ecs::message::MessageReader<bevy_picking::events::PointerPress>,
    hover_map: Res<bevy_picking::hover::HoverMap>,
    primary_window: Query<Entity, With<PrimaryWindow>>,
    mut cameras: bevy_ecs::system::ParamSet<(
        Query<
            (
                Entity,
                &Camera,
                &RenderTarget,
                &GlobalTransform,
                &ViewportGizmoSpawned,
            ),
            (
                With<ViewportGizmo>,
                Without<ViewportGizmoIndicator>,
                Without<ViewportGizmoOverlayCamera>,
            ),
        >,
        Query<
            (&mut Transform, &mut GlobalTransform, Option<&ChildOf>),
            (
                With<ViewportGizmo>,
                Without<ViewportGizmoOverlayCamera>,
                Without<ViewportGizmoIndicator>,
            ),
        >,
    )>,
    indicators: Query<&ViewportGizmoIndicator>,
    indicator_transforms: Query<
        &GlobalTransform,
        (With<ViewportGizmoIndicator>, Without<ViewportGizmo>),
    >,
    parent_transforms: Query<
        &GlobalTransform,
        (
            Without<ViewportGizmo>,
            Without<ViewportGizmoIndicator>,
            Without<ViewportGizmoOverlayCamera>,
        ),
    >,
    #[cfg(feature = "bevy_ui")] nodes: Query<(), With<bevy_ui::Node>>,
    #[cfg(feature = "bevy_ui")] viewports: Query<&bevy_ui::widget::ViewportNode>,
) {
    let primary = primary_window.iter().next();
    let mut best: Option<AxisClick> = None;

    // A `ViewportNode` press arrives twice: once from the window pointer, then
    // again from the remapped viewport pointer. Only the pointer whose target
    // matches the camera may align the view, otherwise the second press lands
    // on whatever axis moved under the cursor after the first snap.
    for press in presses.read() {
        if press.button != bevy_picking::pointer::PointerButton::Primary {
            continue;
        }

        for (camera_entity, camera, render_target, cam_tf, spawned) in &cameras.p0() {
            if !camera.is_active {
                continue;
            }
            let Ok(indicator) = indicators.get(spawned.indicator) else {
                continue;
            };
            let Ok(gizmo_tf) = indicator_transforms.get(spawned.indicator) else {
                continue;
            };
            let Some(pointer) = pointer_position_in_camera(
                camera,
                render_target,
                primary,
                &press.pointer.target,
                press.pointer.position,
            ) else {
                continue;
            };
            if pointer_blocked_by_ui(
                &hover_map,
                press.pointer.id,
                camera_entity,
                #[cfg(feature = "bevy_ui")]
                &nodes,
                #[cfg(feature = "bevy_ui")]
                &viewports,
            ) {
                continue;
            }
            let Some(hit) = hit_axis_handle(camera, cam_tf, gizmo_tf, pointer) else {
                continue;
            };

            let candidate = AxisClick {
                camera: camera_entity,
                camera_order: camera.order,
                handle: hit.handle,
                depth: hit.depth,
                distance: hit.distance,
                pivot: indicator.orbit_pivot,
                orbit_distance: indicator.orbit_distance,
                forward: cam_tf.forward().as_vec3(),
                rotation: cam_tf.rotation(),
                scale: cam_tf.scale(),
            };
            if best
                .as_ref()
                .is_none_or(|current| candidate.is_better_than(current))
            {
                best = Some(candidate);
            }
        }
    }

    let Some(click) = best else {
        return;
    };
    let parent = {
        let poses = cameras.p1();
        poses
            .get(click.camera)
            .ok()
            .and_then(|(_, _, child_of)| child_of.map(ChildOf::parent))
            .and_then(|parent| {
                parent_transforms.get(parent).ok().copied().or_else(|| {
                    poses
                        .get(parent)
                        .ok()
                        .map(|(_, parent_global, _)| *parent_global)
                })
            })
    };
    let mut poses = cameras.p1();
    let Ok((mut transform, mut global_transform, _)) = poses.get_mut(click.camera) else {
        return;
    };

    // Orbit around the camera's current pivot so an off-origin view stays framed.
    let direction = click.handle.view_direction(click.forward);
    let world_translation = click.pivot - direction * click.orbit_distance;
    let mut world_pose = Transform {
        translation: world_translation,
        rotation: click.rotation,
        scale: click.scale,
    };
    world_pose.look_to(direction, axis_view_up(direction));

    if let Some(parent_global) = parent {
        *transform = Transform::from_matrix(Mat4::from(
            parent_global.affine().inverse() * world_pose.compute_affine(),
        ));
        *global_transform = parent_global.mul_transform(*transform);
        return;
    }

    transform.translation = world_pose.translation;
    transform.rotation = world_pose.rotation;
    *global_transform = GlobalTransform::from(*transform);
}

/// Pivot and distance used to place the camera on an axis view.
fn resolve_orbit_pivot(
    camera_position: Vec3,
    forward: Vec3,
    explicit: Option<Vec3>,
    focus: Option<Vec3>,
    fallback_distance: f32,
) -> (Vec3, f32) {
    if let Some(pivot) = explicit.or(focus) {
        let offset = pivot - camera_position;
        if offset.dot(forward) > 0.1 {
            return (pivot, offset.length().max(0.1));
        }
    }

    let distance = fallback_distance.max(DEFAULT_ORBIT_DISTANCE);
    (camera_position + forward * distance, distance)
}

/// Stable up vector for an axis-aligned view. Looking along `Y` cannot use `Y` as up.
#[cfg(feature = "bevy_picking")]
fn axis_view_up(direction: Vec3) -> Vec3 {
    if direction.y.abs() > 0.5 {
        if direction.y < 0.0 {
            Vec3::NEG_Z
        } else {
            Vec3::Z
        }
    } else {
        Vec3::Y
    }
}

#[cfg(feature = "bevy_picking")]
struct AxisClick {
    camera: Entity,
    camera_order: isize,
    handle: AxisHandle,
    depth: f32,
    distance: f32,
    pivot: Vec3,
    orbit_distance: f32,
    forward: Vec3,
    rotation: Quat,
    scale: Vec3,
}

#[cfg(feature = "bevy_picking")]
impl AxisClick {
    fn is_better_than(&self, other: &Self) -> bool {
        self.camera_order > other.camera_order
            || (self.camera_order == other.camera_order
                && hit_is_closer(self.depth, self.distance, other.depth, other.distance))
    }
}

#[cfg(feature = "bevy_picking")]
struct AxisHit {
    handle: AxisHandle,
    depth: f32,
    distance: f32,
}

#[cfg(feature = "bevy_picking")]
fn hit_is_closer(depth: f32, distance: f32, other_depth: f32, other_distance: f32) -> bool {
    depth < other_depth
        || ((depth - other_depth).abs() <= f32::EPSILON && distance < other_distance)
}

#[cfg(feature = "bevy_picking")]
fn hit_axis_handle(
    camera: &Camera,
    cam_tf: &GlobalTransform,
    gizmo_tf: &GlobalTransform,
    pointer: Vec2,
) -> Option<AxisHit> {
    let mut best: Option<AxisHit> = None;
    let camera_rotation = cam_tf.rotation();
    for handle in AXIS_HANDLES {
        let world = gizmo_tf.transform_point(axis_tip_local(camera_rotation, handle.axis, 0.0));
        let Ok(projected) = camera.world_to_viewport_with_depth(cam_tf, world) else {
            continue;
        };
        let edge = world + cam_tf.right().as_vec3() * (AXIS_HANDLE_RADIUS * gizmo_tf.scale().x);
        let radius = camera
            .world_to_viewport(cam_tf, edge)
            .map(|edge| projected.truncate().distance(edge))
            .unwrap_or(0.0)
            + AXIS_HANDLE_HIT_PADDING_PX;
        let distance = pointer.distance(projected.truncate());
        if distance > radius {
            continue;
        }
        let hit = AxisHit {
            handle,
            depth: projected.z,
            distance,
        };
        if best.as_ref().is_none_or(|current| {
            hit_is_closer(hit.depth, hit.distance, current.depth, current.distance)
        }) {
            best = Some(hit);
        }
    }
    best
}

#[cfg(feature = "bevy_picking")]
fn pointer_in_camera_target(
    camera: &Camera,
    render_target: &RenderTarget,
    primary_window: Option<Entity>,
    pointers: &Query<(
        &bevy_picking::pointer::PointerId,
        &bevy_picking::pointer::PointerLocation,
    )>,
) -> Option<(bevy_picking::pointer::PointerId, Vec2)> {
    let target = render_target.normalize(primary_window)?;
    for (pointer_id, location) in pointers {
        let Some(location) = location.location() else {
            continue;
        };
        let Some(position) = pointer_position_in_camera(
            camera,
            render_target,
            primary_window,
            &location.target,
            location.position,
        ) else {
            continue;
        };
        if location.target == target {
            return Some((*pointer_id, position));
        }
    }
    None
}

#[cfg(feature = "bevy_picking")]
fn pointer_position_in_camera(
    camera: &Camera,
    render_target: &RenderTarget,
    primary_window: Option<Entity>,
    pointer_target: &NormalizedRenderTarget,
    pointer_position: Vec2,
) -> Option<Vec2> {
    let target = render_target.normalize(primary_window)?;
    if pointer_target != &target {
        return None;
    }
    let mut position = pointer_position;
    // `ViewportNode` remaps the pointer into camera-viewport space.
    // `world_to_viewport` uses render-target logical space, so add the viewport origin.
    if matches!(target, NormalizedRenderTarget::Image(_))
        && let Some(rect) = camera.logical_viewport_rect()
    {
        position += rect.min;
    }
    let viewport = camera.logical_viewport_rect()?;
    viewport.contains(position).then_some(position)
}

#[cfg(feature = "bevy_picking")]
fn pointer_blocked_by_ui(
    hover_map: &bevy_picking::hover::HoverMap,
    pointer_id: bevy_picking::pointer::PointerId,
    camera_entity: Entity,
    #[cfg(feature = "bevy_ui")] nodes: &Query<(), With<bevy_ui::Node>>,
    #[cfg(feature = "bevy_ui")] viewports: &Query<&bevy_ui::widget::ViewportNode>,
) -> bool {
    #[cfg(not(feature = "bevy_ui"))]
    {
        let _ = (hover_map, pointer_id, camera_entity);
        false
    }
    #[cfg(feature = "bevy_ui")]
    {
        let Some(hits) = hover_map.get(&pointer_id) else {
            return false;
        };
        hits.keys().any(|entity| {
            if !nodes.contains(*entity) {
                return false;
            }
            viewports
                .get(*entity)
                .ok()
                .is_none_or(|viewport| viewport.camera != Some(camera_entity))
        })
    }
}
