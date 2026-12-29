use bevy::asset::{AssetApp, AssetPlugin};
use bevy::camera::visibility::VisibilityPlugin;
use bevy::ecs::world::CommandQueue;
use bevy::image::ImagePlugin;
use bevy::mesh::{skinning::SkinnedMeshInverseBindposes, MeshPlugin};
use bevy::prelude::*;
use bevy::shader::Shader;
use bevy::time::TimeUpdateStrategy;
use bevy_wc3::{
    compile_model, spawn_model, ModelEvent, ModelMaterial, Playback, Wc3BevyPlugin, Wc3Systems,
};
use std::time::Duration;
use wc3::model::{conversion::ImportOptions, io, profiles::Universal};

#[derive(Resource, Default)]
struct Received(Vec<ModelEvent>);

fn receive(mut events: MessageReader<ModelEvent>, mut received: ResMut<Received>) {
    received.0.extend(events.read().cloned());
}

fn event_app(mdl: &str) -> (App, Entity) {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        TransformPlugin,
        VisibilityPlugin,
        MeshPlugin,
        ImagePlugin::default(),
    ));
    app.init_asset::<Shader>();
    app.add_plugins(Wc3BevyPlugin);
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    app.init_resource::<Received>();
    app.add_systems(PostUpdate, receive.after(Wc3Systems::DispatchEvents));
    let source = io::mdlx::decode_mdl(mdl, &ImportOptions::default())
        .unwrap()
        .value
        .widen::<Universal>();
    let mut meshes = Assets::<Mesh>::default();
    let mut bindposes = Assets::<SkinnedMeshInverseBindposes>::default();
    let mut materials = Assets::<ModelMaterial>::default();
    let compiled = compile_model(&source, |_| None).unwrap();
    let prepared = compiled.prepare(&mut meshes, &mut bindposes);
    let mut queue = CommandQueue::default();
    let root = spawn_model(
        &mut Commands::new(&mut queue, app.world()),
        &mut meshes,
        &mut materials,
        &prepared,
        Transform::default(),
    );
    queue.apply(app.world_mut());
    app.world_mut()
        .get_mut::<Playback>(root)
        .unwrap()
        .play_immediately(prepared.clips()[0].0);
    (app, root)
}

#[test]
fn plugin_dispatches_public_messages_to_ordered_application_consumers() {
    let (mut app, root) = event_app(include_str!("fixtures/events.mdl"));
    app.update();
    assert_eq!(app.world().resource::<Received>().0.len(), 1);
    assert_eq!(app.world().resource::<Received>().0[0].root, root);
    app.world_mut().resource_mut::<Received>().0.clear();
    app.world_mut()
        .get_mut::<Playback>(root)
        .unwrap()
        .seek(0.2)
        .unwrap();
    app.update();
    assert!(app.world().resource::<Received>().0.is_empty());
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        100,
    )));
    app.update();
    let received = &app.world().resource::<Received>().0;
    assert_eq!(received.len(), 3);
    assert_eq!(received[0].source_id, received[1].source_id);
    assert_ne!(received[0].source_id, received[2].source_id);
    assert!(
        matches!(received[0].source.as_ref(), bevy_wc3::EventSource::Mdlx(name) if name == "Custom notification")
    );
    assert!(
        matches!(received[1].source.as_ref(), bevy_wc3::EventSource::Mdlx(name) if name == "Custom notification")
    );
    assert!(
        matches!(received[2].source.as_ref(), bevy_wc3::EventSource::Mdlx(name) if name == "SNDxUnresolved")
    );
    assert!(received.iter().all(|event| event.occurrence_time == 0.25));
    assert!((app.world().get::<Playback>(root).unwrap().clip_time - 0.3).abs() < 1e-12);
}

#[test]
fn nonzero_clip_dispatches_final_millisecond_once_at_its_authored_pose() {
    let (mut app, root) = event_app(include_str!("fixtures/offset_event.mdl"));
    app.update();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        100,
    )));
    app.update();
    let received = &app.world().resource::<Received>().0;
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].root, root);
    assert_eq!(received[0].key_time, 0.8);
    assert_eq!(received[0].occurrence_time, 0.1);
    assert!((received[0].transform.translation().length() - 10.).abs() < 1e-5);
    app.update();
    assert_eq!(app.world().resource::<Received>().0.len(), 1);
}
