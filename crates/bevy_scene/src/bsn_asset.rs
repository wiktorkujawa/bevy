//! First-party `.bsn` asset loading (experimental).
//!
//! **Bevy 0.20 does not ship a full on-disk `.bsn` format** equivalent to the `bsn!`
//! macro. Official docs still list that under future work.
//!
//! This module is a stepping stone:
//! - [`BsnSource`] — raw UTF-8 `.bsn` text as an [`Asset`]
//! - [`BsnAssetLoader`] — loads `.bsn` into [`BsnSource`]
//! - [`parse_minimal_bsn`] — parses a small authoring subset
//!   (`#Name`, `Shape`, `Color::srgb`, `Transform::from_xyz`, `--`)
//!
//! Mesh/material construction still happens in application code from the parsed
//! fields — we do **not** yet produce a [`ScenePatch`] from arbitrary BSN text.

use alloc::{string::String, vec::Vec};
use bevy_asset::{io::Reader, Asset, AssetApp, AssetLoader, LoadContext};
use bevy_ecs::{name::Name, world::World};
use bevy_reflect::TypePath;
use thiserror::Error;

/// Raw `.bsn` file contents.
#[derive(Asset, TypePath, Debug, Clone)]
pub struct BsnSource {
    /// UTF-8 source text.
    pub source: String,
}

/// Primitive mesh kind understood by the minimal parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MinimalBsnShape {
    /// Unit cuboid (1×1×1).
    #[default]
    Cuboid,
    /// Sphere of radius 0.5.
    Sphere,
    /// Cone (radius 0.5, height 1.0).
    Cone,
}

/// A single entity parsed from the minimal BSN subset.
#[derive(Debug, Clone, PartialEq)]
pub struct MinimalBsnEntity {
    /// Entity display name (`#Name` syntax).
    pub name: String,
    /// Mesh primitive, if a `Shape …` line was present (defaults to [`MinimalBsnShape::Cuboid`]).
    pub shape: MinimalBsnShape,
    /// RGB color in 0..=1, if a `Color::srgb(...)` line was present.
    pub color: Option<[f32; 3]>,
    /// Translation, if a `Transform::from_xyz` line was present.
    pub translation: Option<[f32; 3]>,
}

/// Errors while reading or parsing `.bsn` assets.
#[derive(Error, Debug)]
pub enum BsnAssetError {
    /// Underlying I/O / asset reader failure.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Source was not valid UTF-8.
    #[error("BSN source is not valid UTF-8: {0}")]
    Utf8(#[from] std::string::FromUtf8Error),
    /// Minimal parser failure.
    #[error("minimal BSN parse error: {0}")]
    Parse(String),
}

/// Loads `.bsn` files into [`BsnSource`].
#[derive(Default, TypePath)]
pub struct BsnAssetLoader;

impl AssetLoader for BsnAssetLoader {
    type Asset = BsnSource;
    type Settings = ();
    type Error = BsnAssetError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _settings: &Self::Settings,
        _load_context: &mut LoadContext<'_>,
    ) -> Result<Self::Asset, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let source = String::from_utf8(bytes)?;
        Ok(BsnSource { source })
    }

    fn extensions(&self) -> &[&str] {
        &["bsn"]
    }
}

/// Parses a minimal BSN-like document:
///
/// ```text
/// #LeftCube
/// Shape Cuboid
/// Color::srgb(0.8, 0.3, 0.3)
/// Transform::from_xyz(-1.5, 0.5, 0.0)
/// --
/// #Ball
/// Shape Sphere
/// Color::srgb(0.3, 0.5, 0.9)
/// Transform::from_xyz(1.5, 0.5, 0.0)
/// ```
///
/// Comments starting with `//` and a wrapping `bsn_list! { ... }` are ignored.
///
/// This is **not** the full `bsn!` grammar — only fields listed above are read.
pub fn parse_minimal_bsn(source: &str) -> Result<Vec<MinimalBsnEntity>, BsnAssetError> {
    let mut entities = Vec::new();
    let mut current_name: Option<String> = None;
    let mut current_shape = MinimalBsnShape::Cuboid;
    let mut current_color: Option<[f32; 3]> = None;
    let mut current_translation: Option<[f32; 3]> = None;

    let flush = |entities: &mut Vec<MinimalBsnEntity>,
                 name: &mut Option<String>,
                 shape: &mut MinimalBsnShape,
                 color: &mut Option<[f32; 3]>,
                 translation: &mut Option<[f32; 3]>| {
        if let Some(name) = name.take() {
            entities.push(MinimalBsnEntity {
                name,
                shape: *shape,
                color: color.take(),
                translation: translation.take(),
            });
            *shape = MinimalBsnShape::Cuboid;
        } else {
            *color = None;
            *translation = None;
            *shape = MinimalBsnShape::Cuboid;
        }
    };

    for raw_line in source.lines() {
        let line = raw_line.trim();
        if line.is_empty()
            || line.starts_with("//")
            || line.starts_with("bsn_list!")
            || line == "{"
            || line == "}"
        {
            continue;
        }
        if line == "--" {
            flush(
                &mut entities,
                &mut current_name,
                &mut current_shape,
                &mut current_color,
                &mut current_translation,
            );
            continue;
        }
        if let Some(rest) = line.strip_prefix('#') {
            flush(
                &mut entities,
                &mut current_name,
                &mut current_shape,
                &mut current_color,
                &mut current_translation,
            );
            let name = rest
                .split_whitespace()
                .next()
                .ok_or_else(|| BsnAssetError::Parse("empty #Name".into()))?
                .to_string();
            current_name = Some(name);
            continue;
        }
        if let Some(shape) = parse_shape(line) {
            current_shape = shape;
            continue;
        }
        if let Some(color) = parse_srgb(line) {
            current_color = Some(color);
            continue;
        }
        if let Some(coords) = parse_from_xyz(line) {
            current_translation = Some(coords);
            continue;
        }
        // Ignore richer Transform { ... } blocks and unknown lines for now.
        if line.starts_with("Transform") {
            continue;
        }
    }
    flush(
        &mut entities,
        &mut current_name,
        &mut current_shape,
        &mut current_color,
        &mut current_translation,
    );
    Ok(entities)
}

fn parse_shape(line: &str) -> Option<MinimalBsnShape> {
    let rest = line.strip_prefix("Shape")?.trim();
    match rest {
        "Cuboid" | "Cube" => Some(MinimalBsnShape::Cuboid),
        "Sphere" => Some(MinimalBsnShape::Sphere),
        "Cone" => Some(MinimalBsnShape::Cone),
        _ => None,
    }
}

fn parse_srgb(line: &str) -> Option<[f32; 3]> {
    let start = line.find("Color::srgb(")?;
    let after = &line[start + "Color::srgb(".len()..];
    let end = after.find(')')?;
    let inner = &after[..end];
    let mut parts = inner.split(',').map(|p| p.trim().parse::<f32>().ok());
    let r = parts.next()??;
    let g = parts.next()??;
    let b = parts.next()??;
    Some([r, g, b])
}

fn parse_from_xyz(line: &str) -> Option<[f32; 3]> {
    let start = line.find("Transform::from_xyz(")?;
    let after = &line[start + "Transform::from_xyz(".len()..];
    let end = after.find(')')?;
    let inner = &after[..end];
    let mut parts = inner.split(',').map(|p| p.trim().parse::<f32>().ok());
    let x = parts.next()??;
    let y = parts.next()??;
    let z = parts.next()??;
    Some([x, y, z])
}

/// Spawns each parsed minimal entity into `world` with a custom spawn callback
/// (so callers can attach `Transform` / meshes without adding those deps here).
pub fn spawn_minimal_bsn_with<F>(world: &mut World, entities: &[MinimalBsnEntity], mut spawn_one: F)
where
    F: FnMut(&mut World, &MinimalBsnEntity),
{
    for entity in entities {
        spawn_one(world, entity);
    }
}

/// Convenience spawn using only [`Name`].
pub fn spawn_minimal_bsn_names(world: &mut World, entities: &[MinimalBsnEntity]) {
    spawn_minimal_bsn_with(world, entities, |world, entity| {
        world.spawn(Name::new(entity.name.clone()));
    });
}

/// Registers [`BsnSource`] and [`BsnAssetLoader`].
pub fn register_bsn_asset(app: &mut bevy_app::App) {
    app.init_asset::<BsnSource>()
        .register_asset_loader(BsnAssetLoader);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_shaped_colored_entities() {
        let src = r#"
// comment
bsn_list! {
    #LeftCube
    Shape Cuboid
    Color::srgb(0.8, 0.3, 0.3)
    Transform::from_xyz(-1.5, 0.5, 0.0)
    --
    #Ball
    Shape Sphere
    Color::srgb(0.3, 0.5, 0.9)
    Transform::from_xyz(1.5, 0.5, 0.0)
    --
    #Spike
    Shape Cone
    Color::srgb(0.95, 0.75, 0.2)
    Transform::from_xyz(0.0, 0.5, -1.5)
}
"#;
        let entities = parse_minimal_bsn(src).unwrap();
        assert_eq!(entities.len(), 3);
        assert_eq!(entities[0].name, "LeftCube");
        assert_eq!(entities[0].shape, MinimalBsnShape::Cuboid);
        assert_eq!(entities[0].color, Some([0.8, 0.3, 0.3]));
        assert_eq!(entities[0].translation, Some([-1.5, 0.5, 0.0]));
        assert_eq!(entities[1].shape, MinimalBsnShape::Sphere);
        assert_eq!(entities[2].shape, MinimalBsnShape::Cone);
        assert_eq!(entities[2].color, Some([0.95, 0.75, 0.2]));
    }
}
