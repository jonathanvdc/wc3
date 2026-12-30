use glam::Vec3;
use wc3::model::IntoPackedArray;
use wc3::model::{Construct as SlotConstruct, PropertyValues as SlotValues};
#[path = "mdlx/graph.rs"]
mod graph;
use std::borrow::Cow;
use wc3::model::{
    conversion::{self, ExportOptions, ImportOptions, UnknownPolicy},
    formats::mdlx::{self, mdl::Read as _, mdx::Write as _},
    io,
    profiles::{mdlx as profile, Mdlx, Universal},
    DynamicTrack, Model, TimeSource,
};
fn source() -> mdlx::Document<'static, mdlx::V800> {
    mdlx::Document::decode_mdl(include_str!("../../fixtures/mdl/quad_model.mdl")).unwrap()
}
#[test]
fn shared_geoset_lod_sentinel_is_not_a_numbered_level() {
    let reforged = include_str!("../../fixtures/mdl/quad_model.mdl")
        .replace("FormatVersion 800", "FormatVersion 900");
    let mut native = mdlx::Document::<mdlx::V900>::decode_mdl(&reforged).unwrap();
    for (raw, expected) in [(0, Some(0)), (2, Some(2)), (u32::MAX, None)] {
        native
            .geosets_mut()
            .next()
            .unwrap()
            .set_level_of_detail(raw);
        let model = io::mdlx::import(&native, &ImportOptions::default())
            .unwrap()
            .value;
        assert_eq!(model.instances().values().next().unwrap().lod, expected);
        let output = io::mdlx::export::<mdlx::V900>(&model, &ExportOptions::default())
            .unwrap()
            .value;
        assert_eq!(output.geosets().next().unwrap().level_of_detail(), raw);
    }

    let classic = source();
    let mut model = io::mdlx::import(&classic, &ImportOptions::default())
        .unwrap()
        .value;
    let (id, instance) = model.instances().iter().next().unwrap();
    assert_eq!(instance.lod, None);
    let output = io::mdlx::export::<mdlx::V900>(&model, &ExportOptions::default())
        .unwrap()
        .value;
    assert_eq!(output.geosets().next().unwrap().level_of_detail(), u32::MAX);
    let mut instance = instance.clone();
    instance.lod = Some(u32::MAX);
    model
        .edit(|draft| draft.set_instance(id, instance))
        .unwrap();
    assert!(io::mdlx::export::<mdlx::V900>(&model, &ExportOptions::default()).is_err());
    let output = io::mdlx::export::<mdlx::V900>(
        &model,
        &ExportOptions {
            loss_policy: conversion::LossPolicy::Drop,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(output
        .report
        .issues
        .iter()
        .any(|issue| issue.path == "mesh.lod" && issue.kind == conversion::IssueKind::Dropped));
    assert_eq!(
        output.value.geosets().next().unwrap().level_of_detail(),
        u32::MAX
    );
}

#[test]
fn native_model_sequence_and_geoset_metadata_rebuilds_without_source_bytes() {
    let mut source = source();
    let mut info = source.model_info().unwrap();
    info.blend_time = 123;
    info.animation_file_name
        .set_text("Units\\Pose.mdx")
        .unwrap();
    source.set_model_info(&info);
    let sequence = source.sequences_mut().next().unwrap();
    sequence.move_speed = 7.;
    sequence.rarity = 0.125;
    sequence.sync_point = 42;
    source
        .geosets_mut()
        .next()
        .unwrap()
        .set_raw_unselectable(0xa5);
    let asset = io::mdlx::import(&source, &ImportOptions::default())
        .unwrap()
        .value;

    let output = io::mdlx::export::<mdlx::V800>(&asset, &ExportOptions::default())
        .unwrap()
        .value;
    assert_eq!(output.model_info().unwrap().blend_time, 123);
    assert_eq!(
        output.model_info().unwrap().animation_file_name.text(),
        "Units\\Pose.mdx"
    );
    let sequence = output.sequences().next().unwrap();
    assert_eq!(sequence.move_speed, 7.);
    assert_eq!(sequence.rarity, 0.125);
    assert_eq!(sequence.sync_point, 42);
    assert!(output.geosets().next().unwrap().unselectable());
}

#[test]
fn emitter_animation_is_active_and_not_dependent_on_source_bytes() {
    let mut source = source();
    let mut emitter =
        mdlx::emitters::ParticleEmitter2::new(mdlx::scene::Node::new("Emitter", 1).unwrap());
    emitter.emission_rate = mdlx::animation::Animatable::Both {
        value: 5.,
        track: mdlx::animation::Track::linear(
            [
                mdlx::animation::ValueKeyframe {
                    frame: 0,
                    value: 3.,
                },
                mdlx::animation::ValueKeyframe {
                    frame: 1000,
                    value: 10.,
                },
            ],
            None,
        )
        .unwrap(),
    };
    source.set_particle_emitters2([emitter]);
    source.set_pivot_points(&[[0.; 3], [0.; 3]]);
    let asset = io::mdlx::import(&source, &ImportOptions::default())
        .unwrap()
        .value;
    let output = io::mdlx::export::<mdlx::V800>(&asset, &ExportOptions::default())
        .unwrap()
        .value;
    let emitter = output.particle_emitters2().next().unwrap();
    assert_eq!(emitter.emission_rate.value(), Some(&5.));
    assert_eq!(
        emitter
            .emission_rate
            .track()
            .unwrap()
            .linear_keys()
            .unwrap()
            .iter()
            .map(|key| key.value)
            .collect::<Vec<_>>(),
        [3., 10.]
    );
}

#[test]
fn older_native_shader_string_uses_selected_dialect_layout() {
    let mut source = mdlx::Document::<mdlx::V1000>::new();
    source.set_textures([mdlx::materials::Texture::new("Shader.blp").unwrap()]);
    let mut material = mdlx::materials::Material::new();
    material.try_set_shader("Shader_HD_DefaultUnit").unwrap();
    material.layers.push(mdlx::materials::Layer::new());
    source.set_materials([material]);
    let asset = io::mdlx::import(&source, &ImportOptions::default())
        .unwrap()
        .value;
    let output = io::mdlx::export::<mdlx::V1000>(&asset, &ExportOptions::default())
        .unwrap()
        .value;
    assert_eq!(
        output.materials().next().unwrap().try_shader().unwrap(),
        "Shader_HD_DefaultUnit"
    );
    let modern = io::mdlx::export::<mdlx::V1800>(&asset, &ExportOptions::default()).unwrap();
    assert!(modern.report.issues.iter().any(|issue| {
        issue.path == "material.shader" && issue.kind == conversion::IssueKind::Normalized
    }));
    let modern = modern.value;
    assert_eq!(
        modern.materials().next().unwrap().layers[0]
            .try_shader_type()
            .unwrap()
            .id(),
        1
    );
    // Semantic shader variants need no native selector provenance to export again.
    let universal: Model<'_, Universal> = asset.widen();
    let canonical = universal.try_narrow::<Mdlx>().unwrap();
    let output = io::mdlx::export::<mdlx::V1000>(&canonical, &ExportOptions::default())
        .unwrap()
        .value;
    assert_eq!(
        output.materials().next().unwrap().try_shader().unwrap(),
        "Shader_HD_DefaultUnit"
    );
}

#[test]
fn empty_native_tables_do_not_replace_reserved_root() {
    let source = mdlx::Document::<mdlx::V800>::new();
    let asset = io::mdlx::import(&source, &ImportOptions::default())
        .unwrap()
        .value;
    let output = io::mdlx::export::<mdlx::V800>(&asset, &ExportOptions::default())
        .unwrap()
        .value;
    assert_eq!(output.nodes().len(), 0);
    assert_eq!(output.materials().count(), 0);
}
#[test]
fn complete_native_surface_is_an_editable_logical_payload() {
    let source = source();
    let mut imported = io::mdlx::import(&source, &ImportOptions::default()).unwrap();
    let graph = &imported.value;
    let (id, material) = graph.materials().iter().next().unwrap();
    let material = material.surface.clone();
    let opacity = material.steps[0].shader.inputs().opacity;
    imported
        .value
        .edit(|builder| {
            builder.values_mut().set(opacity, 0.25)?;
            builder.set_material_surface(id, material)
        })
        .unwrap();
    let output = io::mdlx::export::<mdlx::V800>(&imported.value, &ExportOptions::default())
        .unwrap()
        .value;
    assert_eq!(
        output.materials().next().unwrap().layers[0].alpha.value(),
        Some(&0.25)
    );
}
#[test]
fn complete_native_emitter_is_an_editable_logical_feature() {
    let mut slot_values = SlotValues::default();
    let mut source = source();
    let mut emitter =
        mdlx::emitters::ParticleEmitter2::new(mdlx::scene::Node::new("Emitter", 1).unwrap());
    emitter.emission_rate = mdlx::animation::Animatable::Static(10.);
    source.set_particle_emitters2([emitter]);
    source.set_pivot_points(&[[0.; 3], [0.; 3]]);
    let mut imported = io::mdlx::import(&source, &ImportOptions::default()).unwrap();
    let graph = &imported.value;
    let (id, mut feature) = graph
        .features()
        .iter()
        .find(|(_, feature)| matches!(feature.payload, profile::Node::Particle2(_)))
        .map(|(id, feature)| (id, feature.payload.clone()))
        .unwrap();
    let profile::Node::Particle2(emitter) = &mut feature else {
        unreachable!()
    };
    emitter.emission.rate = slot_values.add(17.);
    imported
        .value
        .edit(|builder| {
            builder.import_values(&slot_values)?;
            builder.set_feature(id, feature)
        })
        .unwrap();
    let output = io::mdlx::export::<mdlx::V800>(&imported.value, &ExportOptions::default())
        .unwrap()
        .value;
    assert_eq!(
        output
            .particle_emitters2()
            .next()
            .unwrap()
            .emission_rate
            .value(),
        Some(&17.)
    );
}
#[test]
fn unknown_blocks_are_rejected_or_dropped_before_authoring_edits() {
    let mut slot_values = SlotValues::default();
    let mut source = source();
    source.chunks.push(mdlx::chunks::ModelChunk::Unknown(
        mdlx::chunks::UnknownChunk::new(mdlx::chunks::RawChunk::new(
            *b"TEST",
            Cow::Owned(vec![1, 2, 3]),
        ))
        .unwrap(),
    ));
    assert!(io::mdlx::import(&source, &ImportOptions::default()).is_err());
    let mut imported = io::mdlx::import(
        &source,
        &ImportOptions {
            unknown: UnknownPolicy::Drop,
            ..SlotConstruct::construct(&mut slot_values)
        },
    )
    .unwrap();

    assert!(imported
        .report
        .issues
        .iter()
        .any(|issue| issue.path == "chunks" && issue.kind == conversion::IssueKind::Dropped));
    assert!(source
        .chunks
        .iter()
        .any(|chunk| matches!(chunk, mdlx::chunks::ModelChunk::Unknown(_))));
    let graph = &imported.value;
    let (id, mesh) = graph.meshes().iter().next().unwrap();
    let mut mesh = mesh.clone();
    mesh.geometry = mesh
        .geometry
        .clone()
        .with_positions(
            (mesh
                .positions()
                .iter()
                .map(|position| position.map(|value| value + 1.))
                .collect::<Vec<_>>())
            .into_packed_array(),
        )
        .unwrap();
    imported
        .value
        .edit(|builder| builder.set_mesh(id, mesh))
        .unwrap();
    let output = io::mdlx::export::<mdlx::V800>(&imported.value, &ExportOptions::default())
        .unwrap()
        .value;
    assert!(output
        .chunks
        .iter()
        .all(|chunk| !matches!(chunk, mdlx::chunks::ModelChunk::Unknown(_))));
}
#[test]
fn spline_keys_materialize_once_and_remain_editable() {
    let mut source = source();
    source.bones_mut().next().unwrap().node.translation = Some(
        mdlx::animation::Track::hermite(
            [
                mdlx::animation::TangentKeyframe {
                    frame: 0,
                    value: [0.; 3],
                    in_tangent: [0.; 3],
                    out_tangent: [1.; 3],
                },
                mdlx::animation::TangentKeyframe {
                    frame: 1000,
                    value: [2.; 3],
                    in_tangent: [1.; 3],
                    out_tangent: [2.; 3],
                },
            ],
            Some(0),
        )
        .unwrap(),
    );
    source.set_global_sequences(&[2000]);
    let mut imported = io::mdlx::import(&source, &ImportOptions::default()).unwrap();
    let graph = &imported.value;
    let DynamicTrack::Vector3(mut track) = graph
        .global_tracks()
        .find(|v| matches!(v.clock(), TimeSource::Shared(_)))
        .unwrap()
        .clone()
    else {
        panic!("translation curve missing")
    };
    assert!(matches!(track.clock, TimeSource::Shared(_)));
    assert!(track.curve.values().is_owned());
    let mut values = track.curve.values().to_vec();
    values[1] = Vec3::from_array([3.; 3]);
    track.curve = wc3::model::Curve::hermite(
        track.curve.times().to_vec(),
        (values).into_packed_array(),
        track.curve.hermite_derivatives().unwrap().incoming.clone(),
        track.curve.hermite_derivatives().unwrap().outgoing.clone(),
    )
    .unwrap();
    imported
        .value
        .edit(|builder| {
            let id = builder.model().global_animations()[0];
            let mut animation = builder.model().animation(id).unwrap().clone();
            animation.tracks[0] = DynamicTrack::Vector3(track);
            builder.set_animation(id, animation)
        })
        .unwrap();
    let output = io::mdlx::export::<mdlx::V800>(&imported.value, &ExportOptions::default())
        .unwrap()
        .value;
    assert_eq!(
        output
            .bones()
            .next()
            .unwrap()
            .node
            .translation
            .as_ref()
            .unwrap()
            .hermite_keys()
            .unwrap()
            .get(1)
            .unwrap()
            .value,
        [3.; 3]
    );
    assert_eq!(output.global_sequences(), [2000]);
}
#[test]
fn ambient_illumination_and_nonlooping_clips_preserve_behavior() {
    let mut source = source();
    source.set_lights([mdlx::scene::Light::new(
        mdlx::scene::Node::new("Ambient", 9).unwrap(),
        mdlx::scene::LightType::Ambient,
    )]);
    source
        .sequences_mut()
        .next()
        .unwrap()
        .flags
        .set_non_looping(true);
    let imported = io::mdlx::import(&source, &ImportOptions::default()).unwrap();
    assert!(!imported.value.clips().iter().next().unwrap().1.is_looping());
    let output = io::mdlx::export::<mdlx::V800>(&imported.value, &ExportOptions::default())
        .unwrap()
        .value;
    assert_eq!(
        output.lights().next().unwrap().light_type,
        mdlx::scene::LightType::Ambient
    );
    assert!(output.sequences().next().unwrap().flags.non_looping());
}

#[test]
fn owned_import_survives_native_document_and_input_drop() {
    let imported = {
        let input = include_str!("../../fixtures/mdl/quad_model.mdl").to_owned();
        let document = mdlx::Document::<mdlx::V800>::decode_mdl(&input).unwrap();
        io::mdlx::import_owned(&document, &ImportOptions::default())
            .unwrap()
            .value
    };
    assert_eq!(imported.name(), "Quad");
    let positions = imported.meshes().iter().next().unwrap().1.positions();
    assert_eq!(positions.len(), 4);
    assert!(positions.is_owned());
    let output = io::mdlx::export::<mdlx::V800>(&imported, &ExportOptions::default())
        .unwrap()
        .value;
    assert_eq!(output.geosets().next().unwrap().vertices().len(), 4);
    assert_eq!(
        output.textures().next().unwrap().path.text(),
        "Textures\\Quad.blp"
    );
}

#[test]
fn borrowed_import_retains_native_vertex_storage() {
    let document = source();
    let source_positions = document.geosets().next().unwrap().vertices();
    let imported = io::mdlx::import(&document, &ImportOptions::default())
        .unwrap()
        .value;
    let positions = imported.meshes().iter().next().unwrap().1.positions();
    assert!(!positions.is_owned());
    assert_eq!(
        positions.as_bytes().as_ptr(),
        source_positions.as_bytes().as_ptr()
    );
}

#[test]
fn direct_decoders_produce_independent_semantic_models() {
    let text = include_str!("../../fixtures/mdl/quad_model.mdl");
    let native = mdlx::Document::<mdlx::V800>::decode_mdl(text).unwrap();
    let bytes = native.encode_mdx().unwrap();
    let from_text = io::mdlx::decode_mdl(text, &ImportOptions::default())
        .unwrap()
        .value;
    let from_bytes = io::mdlx::decode_mdx(&bytes, &ImportOptions::default())
        .unwrap()
        .value;
    drop(bytes);
    drop(native);
    assert_eq!(from_text.name(), from_bytes.name());
    assert_eq!(
        from_text.meshes().iter().next().unwrap().1.positions(),
        from_bytes.meshes().iter().next().unwrap().1.positions()
    );
    assert!(from_text
        .meshes()
        .iter()
        .next()
        .unwrap()
        .1
        .positions()
        .is_owned());
    assert!(from_bytes
        .meshes()
        .iter()
        .next()
        .unwrap()
        .1
        .positions()
        .is_owned());
}

#[test]
fn semantic_export_restores_native_node_kinds_for_mdl() {
    use mdlx::mdl::Write as _;
    let text = format!(
        "{}\n{}\n{}\n{}",
        include_str!("../../fixtures/mdl/quad_model.mdl")
            .replace("FormatVersion 800", "FormatVersion 1100"),
        r#"
        Helper "Helper" { ObjectId 10, }
        Light "Light" { ObjectId 11, Ambient, }
        Attachment "Attachment" { ObjectId 12, }
        ParticleEmitter "Particle" { ObjectId 13, }
        RibbonEmitter "Ribbon" { ObjectId 14, Rows 1, Columns 1, MaterialID 0, }
        EventObject "Event" { ObjectId 15, EventTrack 1 { 10, } }
        CollisionShape "Collision" { ObjectId 16, Sphere, Vertices 1 { { 0.0, 0.0, 0.0 }, } BoundsRadius 1.0, }
        "#,
        include_str!("../../fixtures/mdl/smoke.mdl"),
        include_str!("../../fixtures/mdl/popcorn_fire.mdl"),
    );
    let source = mdlx::Document::<mdlx::V1100>::decode_mdl(&text).unwrap();
    let semantic = io::mdlx::import_owned(&source, &ImportOptions::default())
        .unwrap()
        .value;
    let output = io::mdlx::export::<mdlx::V1100>(&semantic, &ExportOptions::default())
        .unwrap()
        .value;
    let encoded = output.encode_mdl().unwrap();
    let decoded = mdlx::Document::<mdlx::V1100>::decode_mdl(&encoded).unwrap();
    assert_eq!(decoded.bones().count(), source.bones().count());
    assert!(decoded.helpers().count() >= source.helpers().count());
    assert_eq!(decoded.lights().count(), 1);
    assert_eq!(decoded.attachments().count(), 1);
    assert_eq!(decoded.particle_emitters().count(), 1);
    assert_eq!(decoded.particle_emitters2().count(), 1);
    assert_eq!(decoded.try_popcorn_emitters().unwrap().count(), 1);
    assert_eq!(decoded.ribbon_emitters().count(), 1);
    assert_eq!(decoded.event_objects().count(), 1);
    assert_eq!(decoded.collision_shapes().count(), 1);
}

#[test]
fn crystal_exact_six_legacy_roles_preserve_first_pass_and_each_image_track() {
    use wc3::model::formats::mdlx::animation::{Animatable, Sequence, Track, ValueKeyframe};
    use wc3::model::formats::mdlx::materials::{
        Layer, LayerFresnel, Material, ShaderType, Texture,
    };
    let mut source = mdlx::Document::<mdlx::V1000>::new();
    source.set_sequences([Sequence::new("Stand", [0, 1000]).unwrap()]);
    source.set_textures((0..6).map(|i| Texture::new(&format!("role-{i}.blp")).unwrap()));
    let mut material = Material::new();
    material.try_set_shader("Shader_HD_Crystal").unwrap();
    material.priority_plane = 7;
    for index in 0..6 {
        let mut layer = Layer::new();
        layer.texture_id = Animatable::Both {
            value: index,
            track: Track::step(
                [
                    ValueKeyframe {
                        frame: 0,
                        value: index,
                    },
                    ValueKeyframe {
                        frame: 1000,
                        value: (index + 1) % 6,
                    },
                ],
                None,
            )
            .unwrap(),
        };
        layer.alpha = Animatable::Static(if index == 0 { 0.42 } else { 0.125 });
        material.layers.push(layer);
    }
    material.layers[0]
        .try_set_emissive_gain(Animatable::Static(2.))
        .unwrap();
    material.layers[0]
        .try_set_fresnel(LayerFresnel {
            color: Animatable::Static([0.2, 0.4, 0.6]),
            opacity: Animatable::Static(0.3),
            team_color: Animatable::Static(0.7),
        })
        .unwrap();
    source.set_materials([material.clone()]);
    let imported = io::mdlx::import(&source, &ImportOptions::default())
        .unwrap()
        .value;
    let (_, value) = imported.materials().iter().next().unwrap();
    assert_eq!(value.surface.steps.len(), 1);
    let profile::Shader::ReforgedCrystal(hd) = &value.surface.steps[0].shader else {
        panic!("Crystal must have its own typed interpretation");
    };
    assert_eq!(
        hd.textures.iter().map(|slot| slot.slot).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5]
    );
    assert_eq!(imported.values()[hd.inputs.opacity], 0.42);
    assert_eq!(imported.values()[hd.inputs.emissive_gain.unwrap()], 2.);
    assert_eq!(imported.values()[hd.fresnel.as_ref().unwrap().opacity], 0.3);
    let universal: Model<'_, Universal> = imported.widen();
    let canonical = universal.try_narrow::<Mdlx>().unwrap();
    let output = io::mdlx::export::<mdlx::V1000>(&canonical, &ExportOptions::default())
        .unwrap()
        .value;
    let output = output.materials().next().unwrap();
    assert_eq!(output.try_shader().unwrap(), "Shader_HD_Crystal");
    assert_eq!(output.priority_plane, 7);
    assert_eq!(output.layers.len(), 6);
    assert_eq!(output.layers[0].alpha.value(), Some(&0.42));
    assert_eq!(
        output.layers[0].try_fresnel().unwrap(),
        material.layers[0].try_fresnel().unwrap()
    );
    for (actual, original) in output.layers.iter().zip(&material.layers) {
        assert_eq!(actual.texture_id, original.texture_id);
    }
    let modern = io::mdlx::export::<mdlx::V1800>(&canonical, &ExportOptions::default())
        .unwrap()
        .value;
    let modern = modern.materials().next().unwrap();
    assert_eq!(modern.layers.len(), 1);
    assert_eq!(
        modern.layers[0].try_shader_type().unwrap(),
        ShaderType::HD_CRYSTAL
    );
}

#[test]
fn crystal_non_six_legacy_layers_remain_independent() {
    use wc3::model::formats::mdlx::materials::{Layer, Material, Texture};
    for count in [1, 5, 7] {
        let mut source = mdlx::Document::<mdlx::V1000>::new();
        source.set_textures([Texture::new("role.blp").unwrap()]);
        let mut material = Material::new();
        material.try_set_shader("Shader_HD_Crystal").unwrap();
        material.layers = (0..count).map(|_| Layer::new()).collect();
        source.set_materials([material]);
        let imported = io::mdlx::import(&source, &ImportOptions::default())
            .unwrap()
            .value;
        let (_, value) = imported.materials().iter().next().unwrap();
        assert_eq!(value.surface.steps.len(), count);
        assert!(value
            .surface
            .steps
            .iter()
            .all(|step| matches!(step.shader, profile::Shader::ReforgedCrystal(_))));
    }
}

#[test]
fn independently_selected_overlapping_clips_preserve_bone_and_surface_playback() {
    use wc3::model::{Animation, AnimationSample, Clip, Curve, EventOccurrence, Quat, Time, Track};
    let mut native = source();
    native.materials_mut().next().unwrap().layers[0].texture_animation_id = 0;
    native.set_texture_animations([mdlx::animation::TextureAnimation::new()]);
    let mut geo = mdlx::animation::GeosetAnimation::new(0);
    geo.flags.set_color(true);
    native.set_geoset_animations([geo]);
    native.set_global_sequences(&[2000]);
    native.set_event_objects([mdlx::scene::EventObject::new(
        mdlx::scene::Node::new("Event", 1).unwrap(),
        u32::MAX,
        &[],
    )]);
    native.set_pivot_points(&[[0.; 3]; 2]);
    let mut model = io::mdlx::import(&native, &ImportOptions::default())
        .unwrap()
        .value;
    let old_clip = model.clips().iter().next().unwrap().0;
    let event = model.event_sources().iter().next().unwrap().0;
    let clock = model.clocks().iter().next().unwrap().0;
    let properties = |model: &Model<'_, Mdlx>| {
        let node = model
            .nodes()
            .iter()
            .find(|(_, n)| n.name == "Bone_Root")
            .unwrap()
            .1;
        let input = model.materials().iter().next().unwrap().1.surface.steps[0]
            .shader
            .inputs();
        let geo = model
            .features()
            .iter()
            .find_map(|(_, f)| match &f.payload {
                profile::Node::GeometryAnimation(geo) => Some(geo),
                _ => None,
            })
            .unwrap();
        (
            node.transform.translation,
            node.transform.rotation,
            node.transform.scale,
            input.opacity,
            input.binding.coordinates.transform.translation,
            input.binding.coordinates.transform.scale,
            geo.color,
        )
    };
    let (translation, rotation, scale, opacity, uv, uv_scale, tint) = properties(&model);
    let time = |v| Time::seconds(v).unwrap();
    let mut clips = vec![old_clip];
    model
        .edit(|builder| {
            builder.values_mut().set(translation, Vec3::splat(37.))?;
            builder.values_mut().set(uv_scale, Vec3::splat(1.7))?;
            let global = builder.add_animation(Animation {
                tracks: vec![DynamicTrack::Vector3(Track {
                    target: scale,
                    clock: TimeSource::Shared(clock),
                    curve: Curve::linear(
                        vec![time(0.), time(2.)],
                        vec![Vec3::ONE, Vec3::splat(2.)].into_packed_array(),
                    )
                    .unwrap(),
                })],
                ..Default::default()
            });
            builder.add_global_animation(global)?;
            for (index, name) in ["Open", "Close", "Idle"].into_iter().enumerate() {
                let index = index as f32;
                let vector = |slot, a, b| {
                    DynamicTrack::Vector3(Track {
                        target: slot,
                        clock: TimeSource::Animation,
                        curve: Curve::linear(
                            vec![time(0.), time(1.)],
                            vec![a, b].into_packed_array(),
                        )
                        .unwrap(),
                    })
                };
                let mut tracks = vec![
                    DynamicTrack::Rotation(Track {
                        target: rotation,
                        clock: TimeSource::Animation,
                        curve: Curve::linear(
                            vec![time(0.), time(1.)],
                            vec![
                                Quat::from_rotation_x(index * 0.3),
                                Quat::from_rotation_x(index * 0.3 + 0.2),
                            ]
                            .into_packed_array(),
                        )
                        .unwrap(),
                    }),
                    DynamicTrack::Scalar(Track {
                        target: opacity,
                        clock: TimeSource::Animation,
                        curve: Curve::linear(
                            vec![time(0.), time(1.)],
                            vec![index * 0.2, index * 0.2 + 0.1].into_packed_array(),
                        )
                        .unwrap(),
                    }),
                    vector(uv, Vec3::splat(index * 0.2), Vec3::splat(index * 0.2 + 0.1)),
                    vector(
                        tint,
                        Vec3::splat(index * 0.2),
                        Vec3::splat(index * 0.2 + 0.1),
                    ),
                ];
                // The final clip selects no translation curve; authored rest still applies.
                if index != 2. {
                    tracks.push(vector(
                        translation,
                        Vec3::splat(index * 10.),
                        Vec3::splat(index * 10. + 10.),
                    ));
                }
                let local = builder.add_animation(Animation {
                    tracks,
                    ..Default::default()
                });
                builder.add_animation_event(
                    local,
                    EventOccurrence {
                        source: event,
                        time: time(0.5),
                    },
                )?;
                let clip = Clip::named(name)
                    .once()
                    .with_duration(time(1.))
                    .with_animation(local);
                if index == 0. {
                    builder.set_clip(old_clip, clip)?;
                } else {
                    clips.push(builder.add_clip(clip)?);
                }
            }
            Ok(())
        })
        .unwrap();
    let output = io::mdlx::export::<mdlx::V800>(&model, &ExportOptions::default())
        .unwrap()
        .value;
    let intervals = output.sequences().map(|s| s.interval).collect::<Vec<_>>();
    assert_eq!(intervals, [[0, 1000], [1001, 2001], [2002, 3002]]);
    assert_eq!(
        *output.event_objects().next().unwrap().frames(),
        [500, 1501, 2502]
    );
    assert_eq!(output.global_sequences(), [2000]);
    let bytes = output.encode_mdx().unwrap();
    let decoded = io::mdlx::decode_mdx(&bytes, &ImportOptions::default())
        .unwrap()
        .value;
    let (dst_t, dst_r, dst_s, dst_o, dst_uv, dst_uv_scale, dst_tint) = properties(&decoded);
    for (&src, (dst, _)) in clips.iter().zip(decoded.clips()) {
        for local in [0., 0.2, 0.5, 0.9, 1.] {
            let values = |model: &Model<'_, Mdlx>, clip| {
                model
                    .animation_sample(AnimationSample {
                        clip: Some(clip),
                        clip_time: time(local),
                        shared_time: time(0.7),
                    })
                    .unwrap()
                    .evaluate()
            };
            let src = values(&model, src);
            let dst = values(&decoded, dst);
            assert!((*src.get(translation).unwrap() - *dst.get(dst_t).unwrap()).length() < 1e-5);
            assert!(
                src.get(rotation)
                    .unwrap()
                    .dot(*dst.get(dst_r).unwrap())
                    .abs()
                    > 0.99999
            );
            assert!((*src.get(scale).unwrap() - *dst.get(dst_s).unwrap()).length() < 1e-5);
            assert!((src.get(opacity).unwrap() - dst.get(dst_o).unwrap()).abs() < 1e-5);
            assert!((*src.get(uv).unwrap() - *dst.get(dst_uv).unwrap()).length() < 1e-5);
            assert!(
                (*src.get(uv_scale).unwrap() - *dst.get(dst_uv_scale).unwrap()).length() < 1e-5
            );
            assert!((*src.get(tint).unwrap() - *dst.get(dst_tint).unwrap()).length() < 1e-5);
        }
    }
    // A single native track has one interpolation assignment. A genuinely different
    // mode in another non-constant clip is rejected by default and recorded on lossy export.
    let mut mixed = model.clone();
    mixed
        .edit(|builder| {
            let id = builder.model().clip(clips[1]).unwrap().animations[0];
            let mut animation = builder.model().animation(id).unwrap().clone();
            for channel in &mut animation.tracks {
                if let DynamicTrack::Scalar(track) = channel {
                    if track.target == opacity {
                        track.curve =
                            Curve::step(track.curve.times().clone(), track.curve.values().clone())
                                .unwrap();
                    }
                }
            }
            builder.set_animation(id, animation)
        })
        .unwrap();
    let error = io::mdlx::export::<mdlx::V800>(&mixed, &ExportOptions::default()).unwrap_err();
    assert!(error.to_string().contains("different interpolation"));
    let lossy = io::mdlx::export::<mdlx::V800>(
        &mixed,
        &ExportOptions {
            loss_policy: wc3::model::conversion::LossPolicy::Drop,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(lossy
        .report
        .issues
        .iter()
        .any(|issue| issue.description.contains("different interpolation")));
}

#[test]
fn millisecond_clip_end_survives_sampling_and_independent_export() {
    use mdlx::animation::{Animatable, Sequence, Track, ValueKeyframe};
    use wc3::model::{AnimationProgram, AnimationSample, Time};
    let mut native = source();
    // 0.7 + 0.1 rounds just below the final key at 0.8 seconds.
    let mut sequence = Sequence::new("Strike", [700, 800]).unwrap();
    sequence.flags.set_non_looping(true);
    native.set_sequences([sequence, Sequence::new("Idle", [700, 800]).unwrap()]);
    native.bones_mut().next().unwrap().node.translation = Some(
        Track::linear(
            [
                ValueKeyframe {
                    frame: 700,
                    value: [0.; 3],
                },
                ValueKeyframe {
                    frame: 800,
                    value: [10.; 3],
                },
                ValueKeyframe {
                    frame: 801,
                    value: [90.; 3],
                },
            ],
            None,
        )
        .unwrap(),
    );
    native.materials_mut().next().unwrap().layers[0].alpha = Animatable::Both {
        value: 1.,
        track: Track::step(
            [
                ValueKeyframe {
                    frame: 700,
                    value: 1.,
                },
                ValueKeyframe {
                    frame: 800,
                    value: 0.,
                },
            ],
            None,
        )
        .unwrap(),
    };
    native.set_event_objects([mdlx::scene::EventObject::new(
        mdlx::scene::Node::new("Event", 1).unwrap(),
        u32::MAX,
        &[800, 801],
    )]);
    native.set_pivot_points(&[[0.; 3]; 2]);
    let mut model = io::mdlx::import(&native, &ImportOptions::default())
        .unwrap()
        .value;
    let idle = model.clips().iter().nth(1).unwrap().0;
    model
        .edit(|builder| {
            let mut clip = builder.model().clip(idle).unwrap().clone();
            clip.animations.clear();
            builder.set_clip(idle, clip)
        })
        .unwrap();
    let check = |model: &Model<'_, Mdlx>| {
        let (id, _) = model.clips().iter().next().unwrap();
        let translation = model
            .nodes()
            .values()
            .find(|node| node.name == "Bone_Root")
            .unwrap()
            .transform
            .translation;
        let opacity = model.materials().values().next().unwrap().surface.steps[0]
            .shader
            .inputs()
            .opacity;
        let program = AnimationProgram::compile(model);
        let time = |s| Time::seconds(s).unwrap();
        let request = AnimationSample {
            clip: Some(id),
            clip_time: time(0.05),
            shared_time: time(0.),
        };
        for sample in [
            model.animation_sample(request).unwrap(),
            program.sample(request).unwrap(),
        ] {
            assert_eq!(sample.source_interval(), Some((time(0.7), time(0.8))));
            assert_eq!(sample.animated(&translation), Vec3::splat(5.));
            assert_eq!(sample.animated(&opacity), 1.);
            let end = sample.at_times(time(0.1), time(0.));
            assert_eq!(end.animated(&translation), Vec3::splat(10.));
            assert_eq!(end.animated(&opacity), 0.);
        }
    };
    check(&model);
    let output = io::mdlx::export::<mdlx::V800>(&model, &ExportOptions::default())
        .unwrap()
        .value;
    assert_eq!(*output.event_objects().next().unwrap().frames(), [800]);
    let bytes = output.encode_mdx().unwrap();
    check(
        &io::mdlx::decode_mdx(&bytes, &ImportOptions::default())
            .unwrap()
            .value,
    );
}

#[test]
fn geometry_anchors_do_not_accumulate_across_classic_round_trips() {
    use mdlx::animation::GeosetAnimation;
    let mut native = source();
    native.set_geoset_animations([GeosetAnimation::new(0), GeosetAnimation::new(u32::MAX)]);
    let mut bytes = native.encode_mdx().unwrap();
    for _ in 0..3 {
        let model = io::mdlx::decode_mdx(&bytes, &ImportOptions::default())
            .unwrap()
            .value;
        let out = io::mdlx::export::<mdlx::V800>(&model, &ExportOptions::default())
            .unwrap()
            .value;
        assert_eq!(out.helpers().count(), 0);
        assert_eq!(out.pivot_points(), native.pivot_points());
        assert_eq!(out.geoset_animations().count(), 2);
        assert_eq!(
            out.geosets().next().unwrap().matrix_indices().get(0),
            Some(0)
        );
        bytes = out.encode_mdx().unwrap();
    }
}

fn weighted_quad() -> mdlx::Document<'static, mdlx::V1100> {
    use mdlx::{
        geometry::{BindPoseMatrix, SkinWeights},
        scene::Node,
        V1100,
    };
    use zerovec::ZeroVec;
    let text = include_str!("../../fixtures/mdl/quad_model.mdl")
        .replace("FormatVersion 800", "FormatVersion 1100");
    let mut native = mdlx::Document::<V1100>::decode_mdl(&text).unwrap();
    native.set_helpers([Node::new("Geometry", 1).unwrap()]);
    native.set_pivot_points(&[[1.; 3], [2.; 3]]);
    native.set_bind_poses([BindPoseMatrix([3.; 12]), BindPoseMatrix([4.; 12])]);
    let weights = ZeroVec::alloc_from_slice(
        &[SkinWeights {
            bone_indices: [0u8; 4],
            weights: [255, 0, 0, 0],
        }; 4],
    );
    let mesh = native.geosets_mut().next().unwrap();
    mesh.set_matrix_groups(vec![vec![1]]).unwrap();
    mesh.set_skin_weights(Some(weights)).unwrap();
    native
}

#[test]
fn weighted_geometry_keeps_authored_helper_and_matrix_fallback() {
    use mdlx::V1100;
    let native = weighted_quad();
    let mut bytes = native.encode_mdx().unwrap();
    for _ in 0..3 {
        let model = io::mdlx::decode_mdx(&bytes, &ImportOptions::default())
            .unwrap()
            .value;
        let model = model.widen::<Universal>().try_narrow::<Mdlx>().unwrap();
        let out = io::mdlx::export::<V1100>(&model, &ExportOptions::default())
            .unwrap()
            .value;
        assert_eq!(out.nodes().len(), 2);
        let helper = out.helpers().next().unwrap();
        assert_eq!(helper.name.text(), "Geometry");
        let bone = &out.bones().next().unwrap().node;
        assert_eq!(out.pivot_points().len(), 2);
        assert_eq!(out.pivot_points()[helper.object_id as usize], [2.; 3]);
        assert_eq!(out.pivot_points()[bone.object_id as usize], [1.; 3]);
        for (node, pose) in out.nodes().iter().zip(out.bind_poses()) {
            assert_eq!(
                pose.0,
                if node.object_id == helper.object_id {
                    [4.; 12]
                } else {
                    [3.; 12]
                }
            );
        }
        assert_eq!(out.bind_poses().count(), 2);
        let mesh = out.geosets().next().unwrap();
        assert_eq!(mesh.matrix_indices().get(0), Some(helper.object_id));
        assert_eq!(
            mesh.try_skin_weights()
                .unwrap()
                .unwrap()
                .get(0)
                .unwrap()
                .bone_indices[0] as u32,
            bone.object_id
        );
        bytes = out.encode_mdx().unwrap();
    }
}

#[test]
fn edited_geometry_anchor_remains_a_native_helper() {
    let mut native = source();
    native.set_helpers([mdlx::scene::Node::new("Geometry", 1).unwrap()]);
    native.set_pivot_points(&[[0.; 3]; 2]);
    let mut model = io::mdlx::import_owned(&native, &ImportOptions::default())
        .unwrap()
        .value;
    let id = model.instances().values().next().unwrap().node;
    model
        .edit(|builder| {
            let mut node = builder.model().node(id).unwrap().clone();
            node.name = "GeometryAnimation".into();
            builder.set_node(id, node)
        })
        .unwrap();
    let out = io::mdlx::export::<mdlx::V800>(&model, &ExportOptions::default())
        .unwrap()
        .value;
    let names: Vec<_> = out.helpers().map(|node| node.name.text()).collect();
    assert_eq!(names, ["Geometry", "GeometryAnimation"]);
}

fn weighted_quad_with_camera() -> mdlx::Document<'static, mdlx::V1100> {
    use mdlx::scene::Camera;
    let mut native = weighted_quad();
    let mut camera = Camera::new("View").unwrap();
    camera.field_of_view = 0.76;
    camera.near_clip = 10.;
    camera.far_clip = 1000.;
    native.set_cameras([camera]);
    native
}

#[test]
fn camera_and_geometry_anchors_leave_no_trailing_pivot_slots() {
    use mdlx::{geometry::BindPoseMatrix, V1100};
    let mut native = weighted_quad_with_camera();
    native.set_bind_poses([
        BindPoseMatrix([3.; 12]),
        BindPoseMatrix([4.; 12]),
        BindPoseMatrix([5.; 12]),
    ]);
    let mut bytes = native.encode_mdx().unwrap();
    for _ in 0..2 {
        let model = io::mdlx::decode_mdx(&bytes, &ImportOptions::default())
            .unwrap()
            .value;
        let out = io::mdlx::export::<V1100>(&model, &ExportOptions::default())
            .unwrap()
            .value;
        assert_eq!(out.nodes().len(), 2);
        assert_eq!(out.pivot_points().len(), 2);
        assert_eq!(out.bind_poses().count(), 3);
        assert_eq!(out.bind_poses().last(), Some(&BindPoseMatrix([5.; 12])));
        assert_eq!(out.cameras().count(), 1);
        bytes = out.encode_mdx().unwrap();
    }
}

#[test]
fn matrix_fallback_requires_a_native_node_even_for_camera_anchors() {
    use mdlx::V1100;
    let native = weighted_quad_with_camera();
    for use_camera in [false, true] {
        let mut model = io::mdlx::import_owned(&native, &ImportOptions::default())
            .unwrap()
            .value;
        let (mesh_id, mesh) = model.meshes().iter().next().unwrap();
        let mut mesh = mesh.clone();
        mesh.properties.skin_fallback = use_camera.then(|| {
            model
                .features()
                .values()
                .find(|f| matches!(f.payload, profile::Node::Camera(_)))
                .unwrap()
                .node
        });
        model
            .edit(|builder| builder.set_mesh(mesh_id, mesh))
            .unwrap();
        let out = io::mdlx::export::<V1100>(&model, &ExportOptions::default())
            .unwrap()
            .value;
        let id = out
            .geosets()
            .next()
            .unwrap()
            .matrix_indices()
            .get(0)
            .unwrap();
        let fallback = out.helpers().find(|node| node.object_id == id).unwrap();
        assert_eq!(
            fallback.name.text(),
            if use_camera { "View" } else { "Geometry" }
        );
        let restored = io::mdlx::import_owned(&out, &ImportOptions::default())
            .unwrap()
            .value;
        let repeated = io::mdlx::export::<V1100>(&restored, &ExportOptions::default())
            .unwrap()
            .value;
        assert_eq!(repeated.nodes().len(), out.nodes().len());
    }
}
