//! Loads an experimental `.bsn` file via [`BsnSource`] / [`BsnAssetLoader`].
//!
//! **Important:** Bevy 0.20 does *not* yet parse full on-disk `.bsn` into scenes
//! the way `bsn!` works in Rust. This example uses our minimal parser: mesh shape
//! and color come from the file, then Rust builds `Mesh3d` / materials from those fields.
//!
//! ```bash
//! cargo run --example bsn_asset
//! ```

use bevy::{
    prelude::*,
    scene::{
        parse_minimal_bsn, spawn_minimal_bsn_with, BsnSource, MinimalBsnEntity, MinimalBsnShape,
    },
};

fn main() {
    App::new()
        .add_plugins(DefaultPlugins)
        .add_systems(Startup, (setup_camera_light, load_bsn))
        .add_systems(Update, spawn_when_ready)
        .run();
}

#[derive(Resource)]
struct PendingBsn(Handle<BsnSource>);

#[derive(Resource, Default)]
struct BsnSpawned(bool);

fn setup_camera_light(mut commands: Commands) {
    commands.spawn((
        Camera3d::default(),
        Transform::from_xyz(-4.0, 3.0, 6.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.spawn((
        DirectionalLight {
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(4.0, 8.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
}

fn load_bsn(mut commands: Commands, asset_server: Res<AssetServer>) {
    commands.insert_resource(PendingBsn(asset_server.load("scenes/demo_minimal.bsn")));
    commands.init_resource::<BsnSpawned>();
}

fn spawn_when_ready(
    mut commands: Commands,
    pending: Option<Res<PendingBsn>>,
    sources: Res<Assets<BsnSource>>,
    mut spawned: ResMut<BsnSpawned>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    if spawned.0 {
        return;
    }
    let Some(pending) = pending else {
        return;
    };
    let Some(source) = sources.get(&pending.0) else {
        return;
    };
    let Ok(entities) = parse_minimal_bsn(&source.source) else {
        error!("failed to parse demo_minimal.bsn");
        spawned.0 = true;
        return;
    };

    // Build one mesh/material handle per entity from fields parsed out of the .bsn file.
    let mut prepared: Vec<(MinimalBsnEntity, Handle<Mesh>, Handle<StandardMaterial>)> =
        Vec::with_capacity(entities.len());
    for entity in entities {
        let mesh = meshes.add(mesh_for_shape(entity.shape));
        let [r, g, b] = entity.color.unwrap_or([0.55, 0.55, 0.55]);
        let material = materials.add(Color::srgb(r, g, b));
        prepared.push((entity, mesh, material));
    }

    let count = prepared.len();
    commands.queue(move |world: &mut World| {
        for (entity, mesh, material) in prepared {
            spawn_minimal_bsn_with(world, &[entity], |world, entity| {
                let mut e = world.spawn((
                    Name::new(entity.name.clone()),
                    Mesh3d(mesh.clone()),
                    MeshMaterial3d(material.clone()),
                ));
                if let Some([x, y, z]) = entity.translation {
                    e.insert(Transform::from_xyz(x, y, z));
                }
            });
        }
    });
    info!("spawned {count} entities from .bsn (shape + color from file)");
    spawned.0 = true;
}

fn mesh_for_shape(shape: MinimalBsnShape) -> Mesh {
    match shape {
        MinimalBsnShape::Cuboid => Cuboid::new(1.0, 1.0, 1.0).into(),
        MinimalBsnShape::Sphere => Sphere::new(0.5).into(),
        MinimalBsnShape::Cone => Cone::new(0.5, 1.0).into(),
    }
}
