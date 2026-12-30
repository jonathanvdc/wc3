//! Borrowed vertex arrays and logical joint identities decoded from native geometry.
use super::state::ImportState;
use super::storage::Storage;
use crate::model::conversion::Error;
use crate::model::error::Location;
use crate::model::formats::mdlx::geometry::SkinWeight;
use crate::model::formats::mdlx::{self as native, Dialect, FormatVersion};
use crate::model::io::{materialize, owned};
use crate::model::profiles::mdlx::{self as profile, Bone, GeometryAnchor};
use crate::model::profiles::Mdlx;
use crate::model::ValueGroups;
use crate::model::{
    Bounds, ClipId, ClockId, Draw, Influence, JointInfluences, MaterialId, MdlxGeometry, Mesh,
    MeshInstance, ModelBuilder, NodeId, Skin,
};
use glam::Vec3;
use std::collections::BTreeMap;
use zerovec::ZeroVec;

pub(super) fn read<'source, 'a, D: Dialect, S: Storage<'source, 'a>>(
    source: &'source native::Document<'_, D>,
    builder: &mut ModelBuilder<'a, Mdlx>,
    hierarchy: (&BTreeMap<u32, NodeId>, &[NodeId]),
    materials: &[MaterialId],
    clips: &[(ClipId, f64)],
    globals: &[ClockId],
    profile: &mut ImportState<'a>,
) -> Result<(), Error> {
    let (identities, nodes) = hierarchy;
    let node_indices: BTreeMap<_, _> = nodes
        .iter()
        .enumerate()
        .map(|(index, id)| (*id, index as u32))
        .collect();
    let mut meshes = Vec::new();
    let mut placements = Vec::new();
    for mesh in source.geosets() {
        if mesh.primitive_types().len() != mesh.primitive_counts().len() {
            return Err(Error::requirement(
                Location::new().field("mesh").field("topology"),
                "primitive type and count tables must have matching lengths",
            ));
        }
        if mesh.primitive_types().iter().any(|kind| kind != 4) || mesh.face_indices().len() % 3 != 0
        {
            return Err(Error::requirement(
                Location::new().field("mesh").field("topology"),
                "Warcraft III geometry is not a triangle list",
            ));
        }
        let positions = mesh.vertices();
        let faces = mesh.face_indices();
        let triangles = materialize(faces.len() / 3, move |index| {
            [
                u32::from(faces.get(index * 3).expect("checked triangle index")),
                u32::from(faces.get(index * 3 + 1).expect("checked triangle index")),
                u32::from(faces.get(index * 3 + 2).expect("checked triangle index")),
            ]
        });
        let mut offset = 0usize;
        let groups = mesh
            .primitive_counts()
            .iter()
            .map(|count| {
                if count % 3 != 0 {
                    return Err(Error::requirement(
                        Location::new().field("mesh").field("topology"),
                        "triangle group contains incomplete triangle",
                    ));
                }
                let start = offset;
                offset += count as usize / 3;
                if offset > triangles.len() {
                    return Err(Error::requirement(
                        Location::new().field("mesh").field("topology"),
                        "triangle group exceeds index array",
                    ));
                }
                let data = triangles.clone();
                Ok(materialize(count as usize / 3, move |index| {
                    data.get(start + index).expect("checked triangle group")
                }))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        if offset != triangles.len() {
            return Err(Error::requirement(
                Location::new().field("mesh").field("topology"),
                "triangle groups do not cover index array",
            ));
        }
        let mut geometry = MdlxGeometry::triangle_groups(
            S::array(
                ZeroVec::parse_bytes(positions.as_bytes()).expect("validated canonical array"),
            ),
            groups,
        )?;
        let normals = mesh.normals();
        geometry = geometry.with_normals(S::array(
            ZeroVec::parse_bytes(normals.as_bytes()).expect("validated canonical array"),
        ))?;
        if let Ok(Some(tangents)) = mesh.try_tangents() {
            geometry = geometry.with_tangents(S::array(
                ZeroVec::parse_bytes(tangents.as_bytes()).expect("validated canonical array"),
            ))?;
        }
        geometry = geometry.with_texture_coordinates(
            mesh.uv_sets()
                .iter()
                .map(|uv| {
                    S::array(
                        ZeroVec::parse_bytes(uv.as_bytes()).expect("validated canonical array"),
                    )
                })
                .collect(),
        )?;
        let bounds = Bounds {
            minimum: Vec3::from_array(mesh.extent.minimum),
            maximum: Vec3::from_array(mesh.extent.maximum),
            sphere_radius: mesh.extent.bounds_radius,
        };
        let rows = influences(mesh).map_err(|error| {
            Error::requirement(Location::new().field("mesh").field("skin"), error)
        })?;
        let rows = ValueGroups::from_rows(
            rows.into_iter()
                .map(|row| {
                    row.into_iter()
                        .map(|(id, weight)| {
                            let node = identities.get(&id).ok_or_else(|| {
                                Error::requirement(
                                    Location::new().field("mesh").field("skin"),
                                    "influence references an absent node",
                                )
                            })?;
                            Ok(Influence {
                                joint: node_indices[node],
                                weight,
                            })
                        })
                        .collect::<Result<Vec<_>, Error>>()
                })
                .collect::<Result<Vec<_>, Error>>()?,
        );
        geometry =
            geometry.with_influences(if let Ok(Some(weights)) = mesh.try_skin_weights() {
                let slots = weights
                    .iter()
                    .map(|source| {
                        let mut result = [Influence {
                            joint: 0,
                            weight: 0.,
                        }; 4];
                        for ((slot, bone), weight) in result
                            .iter_mut()
                            .zip(source.bone_indices())
                            .zip(source.weights())
                        {
                            let id = u32::from(bone);
                            slot.joint = identities
                                .get(&id)
                                .map(|node| node_indices[node])
                                .unwrap_or(id);
                            slot.weight = f32::from(weight) / 255.;
                            if weight != 0 && !identities.contains_key(&id) {
                                return Err(Error::requirement(
                                    Location::new().field("mesh").field("skin"),
                                    "weighted joint does not exist",
                                ));
                            }
                        }
                        Ok(result)
                    })
                    .collect::<Result<Vec<_>, Error>>()?;
                JointInfluences::Four(owned(slots))
            } else {
                JointInfluences::MatrixGroups(ValueGroups::from_rows(rows.iter().map(|row| {
                    row.iter()
                        .map(|influence| influence.joint)
                        .collect::<Vec<_>>()
                })))
            })?;
        let mut value = Mesh::<Mdlx>::new(geometry);
        value.name = S::text(mesh.try_name().unwrap_or_default());
        value.bounds = bounds;
        let primitive_count = faces.len() as u32 / 3;
        let mesh_id = builder.add_mesh(value)?;
        meshes.push(mesh_id);
        let skin = builder.add_skin(Skin::identity(nodes.to_vec()))?;
        let mut anchor = builder.new_node(GeometryAnchor::Placement.name());
        anchor.properties.geometry_anchor = Some(GeometryAnchor::Placement);
        let placement = builder.add_node(anchor)?;
        placements.push(placement);
        let material = *materials.get(mesh.material_id as usize).ok_or_else(|| {
            Error::requirement(
                Location::new().field("mesh").field("material"),
                "material does not exist",
            )
        })?;
        let subset = builder.add_primary_subset(mesh_id, 0, primitive_count)?;
        builder.add_instance_with_materials(
            MeshInstance {
                properties: Default::default(),
                node: placement,
                mesh: mesh_id,
                skin: Some(skin),
                draws: vec![Draw::new(subset, Default::default())],
                lod: mesh
                    .try_level_of_detail()
                    .ok()
                    .filter(|&lod| lod != u32::MAX),
                selection_group: mesh.selection_group,
            },
            vec![material],
        )?;
        profile.geometry.push((
            mesh_id,
            profile::MeshProperties {
                skin_fallback: if matches!(mesh.try_skin_weights(), Ok(Some(_)))
                    && mesh.matrix_group_sizes().iter().eq([1])
                    && mesh.matrix_indices().len() == 1
                    && mesh.vertex_groups().iter().all(|group| group == 0)
                {
                    mesh.matrix_indices()
                        .get(0)
                        .and_then(|id| identities.get(&id).copied())
                } else {
                    None
                },
                glider: false,
                unselectable: mesh.unselectable(),
                sequence_bounds: mesh
                    .sequence_extents
                    .iter()
                    .zip(clips)
                    .map(|(extent, (clip, _))| Ok((*clip, super::extents::read(extent)?)))
                    .collect::<Result<Vec<_>, Error>>()?,
                unassigned_bounds: mesh
                    .sequence_extents
                    .iter()
                    .skip(clips.len())
                    .map(super::extents::read)
                    .collect::<Result<Vec<_>, _>>()?,
            },
        ));
    }
    let mut animation_ids = Vec::new();
    {
        let mut decoder = super::animation::Decoder { builder, globals };
        for source in source.geoset_animations() {
            let mesh = if source.geoset_id == u32::MAX {
                None
            } else {
                Some(*meshes.get(source.geoset_id as usize).ok_or_else(|| {
                    Error::requirement(
                        Location::new().field("geometry_animation").field("mesh"),
                        "mesh does not exist",
                    )
                })?)
            };
            let placement = if mesh.is_some() {
                placements[source.geoset_id as usize]
            } else {
                let mut anchor = decoder.builder.new_node(GeometryAnchor::Animation.name());
                anchor.properties.geometry_anchor = Some(GeometryAnchor::Animation);
                decoder.builder.add_node(anchor)?
            };
            let feature = decoder.builder.reserve_feature(placement);

            {
                let payload = profile::Node::GeometryAnimation(profile::GeometryAnimation {
                    mesh,
                    opacity: decoder.bind(
                        &source.alpha,
                        &Location::new().field("geometry").field("OPACITY"),
                        |value| value,
                    )?,
                    color: decoder.bind(
                        &source.color,
                        &Location::new().field("geometry").field("COLOR"),
                        |value| value.into(),
                    )?,
                    use_color: source.flags.color(),
                    drop_shadow: source.flags.drop_shadow(),
                });
                decoder.builder.set_feature(feature, payload)?;
            }
            animation_ids.push(feature);
        }
    }
    for bone in source.bones() {
        profile.bones.push((
            *identities.get(&bone.node.object_id).ok_or_else(|| {
                Error::requirement(Location::new().field("bone"), "node does not exist")
            })?,
            Bone {
                mesh: if bone.geoset_id == u32::MAX {
                    None
                } else {
                    Some(*meshes.get(bone.geoset_id as usize).ok_or_else(|| {
                        Error::requirement(
                            Location::new().field("bone").field("mesh"),
                            "mesh does not exist",
                        )
                    })?)
                },
                animation: if bone.geoset_animation_id == u32::MAX {
                    None
                } else {
                    Some(
                        *animation_ids
                            .get(bone.geoset_animation_id as usize)
                            .ok_or_else(|| {
                                Error::requirement(
                                    Location::new().field("bone").field("animation"),
                                    "geometry animation does not exist",
                                )
                            })?,
                    )
                },
            },
        ));
    }
    for glider in source.gliders() {
        profile
            .gliders
            .push(*meshes.get(glider.geoset_id as usize).ok_or_else(|| {
                Error::requirement(
                    Location::new().field("glider").field("mesh"),
                    "mesh does not exist",
                )
            })?);
    }
    Ok(())
}

fn influences<V: FormatVersion>(
    mesh: &native::Geoset<'_, V>,
) -> Result<Vec<Vec<(u32, f32)>>, String> {
    if let Ok(Some(rows)) = mesh.try_skin_weights() {
        return Ok(rows
            .iter()
            .map(|row| {
                row.bone_indices()
                    .into_iter()
                    .zip(row.weights())
                    .filter(|(_, weight)| *weight != 0)
                    .map(|(bone, weight)| (u32::from(bone), f32::from(weight) / 255.0))
                    .collect()
            })
            .collect());
    }
    let mut groups = Vec::new();
    let indices: Vec<_> = mesh.matrix_indices().iter().collect();
    let mut offset = 0usize;
    for size in mesh.matrix_group_sizes().iter() {
        let end = offset
            .checked_add(size as usize)
            .ok_or("matrix-group length overflow")?;
        let group = indices
            .get(offset..end)
            .ok_or("matrix-group exceeds matrix table")?;
        groups.push(
            group
                .iter()
                .copied()
                .map(|id| (id, 1.0 / size as f32))
                .collect::<Vec<_>>(),
        );
        offset = end;
    }
    if offset != indices.len() {
        return Err("matrix table has unclaimed entries".into());
    }
    mesh.vertex_groups()
        .iter()
        .map(|index| {
            groups
                .get(usize::from(index))
                .cloned()
                .ok_or_else(|| "vertex matrix-group index is out of range".into())
        })
        .collect()
}
