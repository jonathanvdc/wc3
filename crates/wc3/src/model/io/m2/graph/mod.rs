//! Direct native M2 adapters for the independent authoring graph.
use super::*;
use crate::model::common::PackedArray;
use crate::model::error::Location;
use crate::model::io::materialize;
use crate::model::{self as semantic, profiles::m2 as profile};
use glam::Vec3;
use std::collections::HashSet;
mod billboard;
mod companion_scope;
use crate::model::properties::BillboardFlags;
use companion_scope::CompanionScope;
mod actors;
mod actors_export;
pub(super) mod animation;
mod export;
mod geometry;
mod materials;
mod overrides;
mod physics;
use animation::{bind, curve};
use semantic::profiles::NoProperties;
use semantic::profiles::M2 as M2Vocabulary;
pub(in super::super) type Graph<'a> = semantic::Model<'a, M2Vocabulary>;
pub(in super::super) type GraphBuilder<'a> = semantic::ModelBuilder<'a, M2Vocabulary>;
pub use export::export;
use semantic::{DynamicTrack, ImageResource, Property, SharedClock, Texture, Time};

/// Native animation data and its resolved semantic playback identities.
struct AnimationBindings<'view, 'source, 'data, D: Dialect> {
    source: &'view AnimationResolver<'source, 'data, D>,
    clips: &'view [semantic::ClipId],
    clocks: &'view [semantic::ClockId],
}

/// Imports an M2 bundle without a canonical intermediate encoding.
pub(super) fn import<'a, 'data: 'a, D: Dialect>(
    source: &'a Bundle<'data, D>,
    options: &ImportOptions,
) -> Result<Conversion<Model<'a, M2Vocabulary>>, Error>
where
    D::Layout: ParticleConversion + CameraConversion,
    for<'v> <D::Layout as native::HeaderLayout>::Flipbooks<'v>: FlipbookField<'v, D::Layout>,
    <D::Layout as native::records::SequenceLayout>::Timing: SequenceClock,
    <D::Layout as native::records::BoneLayout>::RotationValue: RotationComponents + Send + Sync,
    <D::Layout as native::records::BoneLayout>::NameCrc: NameCrcField,
    <D::Layout as native::records::SequenceLayout>::BlendTime: BlendField,
    <D::Layout as native::records::SkinSectionLayout>::Tail: SectionSorting,
    <<D::Layout as native::records::BoneLayout>::RotationValue as zerovec::ule::AsULE>::ULE:
        Send + Sync,
    <[<D::Layout as native::records::BoneLayout>::RotationValue; 3] as zerovec::ule::AsULE>::ULE:
        Send + Sync,
{
    let mut cores = source.model.cores();
    let core = cores.next().ok_or_else(|| {
        Error::requirement(
            Location::new().field("m2").field("core"),
            "model does not contain a core payload",
        )
    })?;
    if cores.next().is_some() {
        return Err(Error::requirement(
            Location::new().field("m2").field("core"),
            "conversion requires one model core; multiple core payloads are ambiguous",
        ));
    }
    source.validate_complete().map_err(failure)?;
    if source
        .model
        .extensions()
        .filter(|chunk| matches!(chunk, Chunk::TextureCombinerHints(_)))
        .count()
        > 1
    {
        return Err(Error::requirement(
            Location::new().field("m2").field("texture_programs"),
            "multiple TXAC tables are ambiguous during semantic import",
        ));
    }

    for (geometry, field) in [
        (
            true,
            Location::new()
                .field("m2")
                .field("particle")
                .field("geometry_ids"),
        ),
        (
            false,
            Location::new()
                .field("m2")
                .field("particle")
                .field("child_ids"),
        ),
    ] {
        let mut tables = source.model.extensions().filter_map(|chunk| match chunk {
            Chunk::GeometryParticleIds(ids) if geometry => Some(ids),
            Chunk::RecursiveParticleIds(ids) if !geometry => Some(ids),
            _ => None,
        });
        if let Some(ids) = tables.next() {
            if tables.next().is_some() {
                return Err(Error::requirement(
                    field,
                    "multiple particle model ID tables are ambiguous",
                ));
            }
            if ids.len() != core.particles.len() {
                return Err(Error::requirement(
                    field,
                    "particle model ID table must align with core emitters",
                ));
            }
        }
    }
    let mut context = Context::import(options);
    let name = core.name.as_bytes();
    let name = std::str::from_utf8(name.strip_suffix(&[0]).unwrap_or(name))
        .map_err(|error| Error::from_source(Location::new().field("m2").field("name"), error))?;
    let mut builder = GraphBuilder::with_profile(profile::ModelMetadata::default());
    let mut family = profile::ModelMetadata {
        name: Cow::Borrowed(name),
        bounds: optional_bounds(core.bounding),
        flags: profile::values::ModelFlags::from_bits_retain(core.flags.bits()),
        ..Default::default()
    };
    let mut lods = source.model.extensions().filter_map(|chunk| match chunk {
        Chunk::Lod(value) => Some(value),
        _ => None,
    });
    if let Some(lod) = lods.next() {
        if lods.next().is_some() {
            return Err(Error::requirement(
                Location::new().field("m2").field("lod"),
                "multiple LDV1 configurations are ambiguous",
            ));
        }
        family.lod = Some(profile::LodConfiguration {
            flags: profile::values::LodFlags::from_bits_retain(lod.flags.bits()),
            lod_count: lod.lod_count,
            lod_distance: lod.lod_distance,
            particle_bone_lod: lod.particle_bone_lod,
            lod_scale_raw: lod.lod_scale_raw,
            lod_batch_count: lod.lod_batch_count,
            reserved: lod.reserved,
        });
    }
    let texture_ids = source.model.extensions().find_map(|chunk| {
        if let Chunk::TextureIds(ids) = chunk {
            Some(ids)
        } else {
            None
        }
    });
    let mut textures = Vec::new();
    for (index, texture) in core.textures.iter().enumerate() {
        let path = texture.filename.as_bytes();
        let path = path.strip_suffix(&[0]).unwrap_or(path);
        let resource = if let Some(id) = texture_ids
            .and_then(|ids| ids.get(index))
            .filter(|id| *id != 0)
        {
            ImageResource::FileDataId {
                id,
                filename: Cow::Borrowed(path),
            }
        } else if texture.kind == TextureSource::File {
            ImageResource::Path(Cow::Borrowed(path))
        } else {
            ImageResource::Replaceable {
                id: texture.kind.raw(),
                filename: Cow::Borrowed(path),
            }
        };
        let image_resource = builder.intern_image_resource(resource.try_into()?);
        textures.push(semantic::Texture {
            resource: image_resource,
            color_space: semantic::ColorSpace::Unspecified,
            sampler: semantic::Sampler {
                u: if texture.flags.wrap_u() {
                    semantic::AddressMode::Repeat
                } else {
                    semantic::AddressMode::Clamp
                },
                v: if texture.flags.wrap_v() {
                    semantic::AddressMode::Repeat
                } else {
                    semantic::AddressMode::Clamp
                },
            },
        });
    }
    let (owner, bones) = source.bones().map_err(failure)?;
    let nodes: Vec<_> = bones.iter().map(|_| builder.reserve_node()).collect();
    for (index, bone) in bones.iter().enumerate() {
        let mut node = builder.new_node(format!("bone-{index}"));
        if bone.parent_bone_id >= 0 {
            node.parent = Some(*nodes.get(bone.parent_bone_id as usize).ok_or_else(|| {
                Error::requirement(
                    Location::new().field("m2").field("bone").field("parent"),
                    "missing parent bone",
                )
            })?)
        }
        node.transform.pivot = Vec3::from_array(bone.pivot);
        node.inheritance = semantic::Inheritance {
            translation: !bone.flags.dont_inherit_translation(),
            rotation: !bone.flags.dont_inherit_rotation(),
            scale: !bone.flags.dont_inherit_scale(),
        };
        let billboard_flags = BillboardFlags {
            enabled: bone.flags.billboard(),
            x: bone.flags.billboard_lock_x(),
            y: bone.flags.billboard_lock_y(),
            z: bone.flags.billboard_lock_z(),
        };
        node.billboard = billboard::decode(billboard_flags);
        let mut behavior = bone.flags;
        behavior.set_dont_inherit_translation(false);
        behavior.set_dont_inherit_rotation(false);
        behavior.set_dont_inherit_scale(false);
        behavior.set_billboard(false);
        behavior.set_billboard_lock_x(false);
        behavior.set_billboard_lock_y(false);
        behavior.set_billboard_lock_z(false);
        node.properties = Some(profile::BoneProperties {
            billboard_flags,
            key_bone: bone.key_bone_id,
            flags: profile::values::BoneBehaviorFlags::from_bits_retain(behavior.bits()),
            submesh: bone.submesh_id,
            name_crc: bone.name_crc.get(),
        });
        builder.set_node(nodes[index], node)?;
    }
    let animation_source = source.animation_resolver();
    let tables = sequence_tables(source, owner)?;
    let mut clocks = Vec::new();
    for duration in tables.globals.iter() {
        clocks.push(builder.add_clock(if duration == 0 {
            SharedClock::Frozen
        } else {
            SharedClock::Repeating {
                period: Time::seconds(f64::from(duration) / 1000.)?,
            }
        })?)
    }
    let mut clips = Vec::new();
    for seq in tables.sequences {
        let (_, duration) = seq.timing.window();
        clips.push(
            builder.add_clip(
                semantic::Clip::named(format!("animation-{}-{}", seq.id, seq.variation_index))
                    .with_duration(Time::seconds(f64::from(duration) / 1000.)?),
            )?,
        )
    }
    family.animation_lookup = tables
        .lookup
        .iter()
        .map(|i| {
            if i == u16::MAX {
                Ok(None)
            } else {
                clips.get(i as usize).copied().map(Some).ok_or_else(|| {
                    Error::requirement(
                        Location::new().field("m2").field("animation_lookup"),
                        "missing clip",
                    )
                })
            }
        })
        .collect::<Result<_, _>>()?;
    let lookup = if owner == &source.key {
        Some(&core.key_bone_lookup)
    } else {
        source
            .file(owner)
            .and_then(|file| {
                if let File::Skeleton(file) = file {
                    file.as_typed::<D::Layout>()
                } else {
                    None
                }
            })
            .and_then(|file| {
                file.chunks.iter().find_map(|chunk| {
                    if let native::companions::SkeletonChunk::Bones { lookup, .. } = chunk {
                        Some(lookup)
                    } else {
                        None
                    }
                })
            })
    };
    if let Some(lookup) = lookup {
        family.key_bone_lookup = lookup
            .iter()
            .map(|i| {
                if i == u16::MAX {
                    Ok(None)
                } else {
                    nodes.get(i as usize).copied().map(Some).ok_or_else(|| {
                        Error::requirement(
                            Location::new().field("m2").field("key_bone_lookup"),
                            "missing bone",
                        )
                    })
                }
            })
            .collect::<Result<_, _>>()?;
    }
    for (index, sequence) in tables.sequences.iter().enumerate() {
        let (start, _) = sequence.timing.window();
        let id = clips[index];
        let mut flags = profile::values::SequenceFlags::from_bits_retain(sequence.flags.bits());
        flags.set_alias(false);
        builder.set_clip_properties(
            id,
            profile::SequenceProperties {
                alias: if sequence.flags.alias() {
                    Some(*clips.get(sequence.alias_next as usize).ok_or_else(|| {
                        Error::requirement(
                            Location::new().field("m2").field("sequence").field("alias"),
                            "missing clip",
                        )
                    })?)
                } else {
                    None
                },
                animation_id: sequence.id.into(),
                variation: sequence.variation_index,
                movement_speed: sequence.move_speed,
                flags,
                frequency: sequence.frequency,
                replay: [sequence.replay_min, sequence.replay_max],
                blend_time: sequence.blend_time.parts(),
                bounds: optional_bounds(sequence.bounding),
                next_variation: if sequence.variation_next >= 0 {
                    Some(*clips.get(sequence.variation_next as usize).ok_or_else(|| {
                        Error::requirement(
                            Location::new().field("m2").field("sequence").field("next"),
                            "missing variation",
                        )
                    })?)
                } else {
                    None
                },
            },
        )?;
        if sequence.flags.alias() {
            continue;
        }
        for (bone_index, bone) in bones.iter().enumerate() {
            for (target, track) in [
                (
                    builder
                        .model()
                        .node(nodes[bone_index])
                        .unwrap()
                        .transform
                        .translation,
                    &bone.translation,
                ),
                (
                    builder
                        .model()
                        .node(nodes[bone_index])
                        .unwrap()
                        .transform
                        .scale,
                    &bone.scale,
                ),
            ] {
                if track.base.global_sequence != u16::MAX {
                    continue;
                }
                if let Some((curve, global)) = curve::<D, [f32; 3], Vec3>(
                    &animation_source,
                    track,
                    owner,
                    index,
                    start,
                    |v| v.into(),
                )? {
                    animation::insert(
                        &mut builder,
                        Some(id),
                        DynamicTrack::Vector3(bind(curve, global, target, &clocks)?),
                    )?
                }
            }
            if bone.rotation.base.global_sequence == u16::MAX {
                if let Some((curve, global)) = curve(
                    &animation_source,
                    &bone.rotation,
                    owner,
                    index,
                    start,
                    |v| semantic::Quat::from_array(v.floats()),
                )? {
                    let rotation = builder
                        .model()
                        .node(nodes[bone_index])
                        .unwrap()
                        .transform
                        .rotation;
                    animation::insert(
                        &mut builder,
                        Some(id),
                        DynamicTrack::Rotation(bind(curve, global, rotation, &clocks)?),
                    )?
                }
            }
        }
    }
    for (index, bone) in bones.iter().enumerate() {
        for (target, track) in [
            (
                builder
                    .model()
                    .node(nodes[index])
                    .unwrap()
                    .transform
                    .translation,
                &bone.translation,
            ),
            (
                builder.model().node(nodes[index]).unwrap().transform.scale,
                &bone.scale,
            ),
        ] {
            if track.base.global_sequence != u16::MAX {
                if let Some((c, g)) =
                    curve::<D, [f32; 3], Vec3>(&animation_source, track, owner, 0, 0, |v| {
                        Vec3::from_array(v)
                    })?
                {
                    animation::insert(
                        &mut builder,
                        None,
                        DynamicTrack::Vector3(bind(c, g, target, &clocks)?),
                    )?
                }
            }
        }
        if bone.rotation.base.global_sequence != u16::MAX {
            if let Some((c, g)) = curve(&animation_source, &bone.rotation, owner, 0, 0, |v| {
                semantic::Quat::from_array(v.floats())
            })? {
                let rotation = builder
                    .model()
                    .node(nodes[index])
                    .unwrap()
                    .transform
                    .rotation;
                animation::insert(
                    &mut builder,
                    None,
                    DynamicTrack::Rotation(bind(c, g, rotation, &clocks)?),
                )?
            }
        }
    }
    let animation = AnimationBindings {
        source: &animation_source,
        clips: &clips,
        clocks: &clocks,
    };
    geometry::import(
        source,
        &nodes,
        &textures,
        &animation,
        &mut builder,
        &mut context,
    )?;
    actors::import(source, &nodes, &textures, &animation, &mut builder)?;
    let collision_positions = &core.collision_vertices;
    let collision_indices = &core.collision_indices;
    let collision_normals = &core.collision_normals;
    let collision = (!core.collision_vertices.is_empty()).then(|| profile::Collision {
        positions: PackedArray::from_storage(
            (materialize(core.collision_vertices.len(), move |i| {
                collision_positions.get(i).unwrap()
            }))
            .into_storage(),
        ),
        triangles: materialize(core.collision_indices.len() / 3, move |i| {
            std::array::from_fn(|j| u32::from(collision_indices.get(i * 3 + j).unwrap()))
        }),
        normals: PackedArray::from_storage(
            (materialize(core.collision_normals.len(), move |i| {
                collision_normals.get(i).unwrap()
            }))
            .into_storage(),
        ),
        bounds: bounds(core.collision),
    });
    if let Some(collision) = collision {
        builder.add_system(profile::System::Collision(collision))?;
    }
    let companions = CompanionScope::new(source);
    let overrides = overrides::import(source, &nodes, &mut builder, &companions)?;
    if !overrides.is_empty() {
        builder.add_system(profile::System::BoneOverrides(overrides))?;
    }
    for physics in physics::import(source, &nodes, &mut builder, &mut context, &companions)? {
        builder.add_system(profile::System::Physics(physics))?;
    }
    // Native aliases may precede their target and form chains. Resolve only after
    // every independently authored program has been imported.
    for &id in &clips {
        let mut target = id;
        let mut seen = HashSet::new();
        while let Some(next) = builder.model().clip(target).unwrap().properties.alias {
            if !seen.insert(target) {
                return Err(Error::requirement(
                    Location::new().field("m2").field("sequence").field("alias"),
                    "alias cycle",
                ));
            }
            target = next;
        }
        if target != id {
            let animations = builder.model().clip(target).unwrap().animations.clone();
            let mut clip = builder.model().clip(id).unwrap().clone();
            clip.animations = animations;
            builder.set_clip(id, clip)?;
        }
    }
    builder.set_metadata(family);
    let asset = builder.finish()?;
    for chunk in source.model.extensions() {
        match chunk {
            Chunk::TextureCombinerHints(programs) => {
                if programs.len() != core.materials.len() + core.particles.len() {
                    return Err(Error::requirement(Location::new().field("m2").field("texture_programs"), "TXAC must contain one row per native material followed by one row per particle emitter"));
                }
                if programs
                    .iter()
                    .take(core.materials.len())
                    .any(|value| value != [0; 2])
                {
                    context.unsupported(
                        Location::new()
                            .field("m2")
                            .field("material")
                            .field("texture_program"),
                        "nonzero material TXAC selectors have no logical surface mapping",
                    )?;
                }
            }
            Chunk::Core(_)
            | Chunk::Lod(_)
            | Chunk::PhysicsId(_)
            | Chunk::SkinIds(_)
            | Chunk::AnimationIds(_)
            | Chunk::BoneIds(_)
            | Chunk::SkeletonId(_)
            | Chunk::TextureIds(_)
            | Chunk::GeometryParticleIds(_)
            | Chunk::RecursiveParticleIds(_)
            | Chunk::Physics(_)
            | Chunk::Unknown { .. } => {}
            _ => context.unsupported(
                Location::new().field("m2").field("extensions"),
                "extension semantics do not yet have a logical mapping",
            )?,
        }
        if let Chunk::Unknown { .. } = chunk {
            context.unknown_data(
                Location::new().field("m2").field("chunk"),
                "unknown extension has no semantic representation",
            )?;
        }
    }
    Ok(Conversion {
        value: asset,
        report: context.report,
    })
}
// Native tools initialize empty accumulators with either of these extrema. Keep
// other inverted extents as authored values so semantic validation rejects them.
fn optional_bounds(value: native::records::Extent) -> Option<semantic::Bounds> {
    let empty = value.radius == 0.0
        && [10_000_000.0, f32::MAX]
            .into_iter()
            .any(|limit| value.minimum == [limit; 3] && value.maximum == [-limit; 3]);
    (!empty).then(|| bounds(value))
}

pub(super) fn bounds(value: native::records::Extent) -> semantic::Bounds {
    semantic::Bounds {
        minimum: Vec3::from_array(value.minimum),
        maximum: Vec3::from_array(value.maximum),
        sphere_radius: value.radius,
    }
}

/// Finds a native table entry by encoded sampling meaning rather than resource-table identity.
pub(in crate::model::io::m2) fn texture_index(
    model: &Graph<'_>,
    textures: &[Texture],
    image: Texture,
) -> Option<usize> {
    textures.iter().position(|candidate| {
        if *candidate == image {
            return true;
        }
        if candidate.sampler != image.sampler || candidate.color_space != image.color_space {
            return false;
        }
        let (Some(left), Some(right)) = (
            model.image_resource(candidate.resource),
            model.image_resource(image.resource),
        ) else {
            return false;
        };
        if left != right {
            return false;
        }
        true
    })
}
