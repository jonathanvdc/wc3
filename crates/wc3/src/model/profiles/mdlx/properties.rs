//! Layered-model ownership, sequence bounds, and hierarchy controls.
use crate::model::common::IntoOwned;
use crate::model::properties::BillboardFlags;
use crate::model::{
    Bounds, ClipId, EffectResourceId, FeatureId, Link, MeshId, NodeId, ValidateLinks,
};
use std::borrow::Cow;

/// Authored Warcraft III extent, including an explicitly empty occupied volume.
/// Empty extents do not define a bounding box or sphere for culling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Extent {
    /// No occupied volume for this authored state.
    Empty,
    /// Finite occupied bounds and their authored sphere radius.
    Bounds(Bounds),
}
impl Default for Extent {
    fn default() -> Self {
        Self::Bounds(Bounds::default())
    }
}
impl ValidateLinks for Extent {
    fn visit_links(&self, visitor: &mut dyn FnMut(Link)) {
        if let Self::Bounds(bounds) = self {
            if bounds.validate().is_err() {
                visitor(Link::InvalidValue);
            }
        }
    }
}

/// Authored sequence controls beyond common animation timing.
#[derive(Clone, Debug, Default, PartialEq, IntoOwned)]
pub struct SequenceProperties {
    /// Movement speed used by the game animation controller.
    pub move_speed: f32,
    /// Selection rarity within a sequence family.
    pub rarity: f32,
    /// Animation synchronization point.
    pub sync_point: u32,
    /// Authored occupied bounds, or an explicitly empty extent.
    pub extent: Extent,
}
/// Mesh-level Warcraft III controls.
#[derive(Clone, Debug, Default, PartialEq, IntoOwned)]
pub struct MeshProperties {
    /// Native single-matrix fallback for weighted skinning.
    pub skin_fallback: Option<NodeId>,
    /// Include this mesh in glider behavior.
    pub glider: bool,
    /// Disable picking for this mesh.
    pub unselectable: bool,
    /// Sequence-specific authored mesh bounds.
    pub sequence_bounds: Vec<(ClipId, Extent)>,
    /// Additional authored bounding volumes with no declared sequence association.
    pub unassigned_bounds: Vec<Extent>,
}
/// Additional Warcraft III bone controls.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bone {
    /// Restrict a bone to one mesh; none applies to all meshes.
    pub mesh: Option<MeshId>,
    /// Individual geometry-animation feature controlling this bone.
    pub animation: Option<FeatureId>,
}
/// Origin of a semantic node with no corresponding native hierarchy record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeometryAnchor {
    /// A geoset placement.
    Placement,
    /// A geoset animation without a target mesh.
    Animation,
}

impl GeometryAnchor {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Placement => "Geometry",
            Self::Animation => "GeometryAnimation",
        }
    }
}

/// Warcraft III authoring controls attached directly to one hierarchy node.
#[derive(Clone, Debug, Default, PartialEq, IntoOwned)]
pub struct NodeProperties {
    /// Synthesized to host a geoset or geometry animation without a native hierarchy record.
    pub geometry_anchor: Option<GeometryAnchor>,
    /// Original native billboard declarations. Export retains them only when their
    /// effective behavior agrees with the node's current semantic billboard.
    pub billboard_flags: BillboardFlags,
    /// Optional deformation-joint gate controls.
    pub bone: Option<Bone>,
    /// Optional authored bind-pose matrix, without an inferred matrix convention.
    pub bind_pose: Option<[f32; 12]>,
}
/// A named facial-animation target and its independently owned effect resource.
#[derive(Clone, Debug, PartialEq, IntoOwned)]
pub struct FaceEffect<'a> {
    /// Name identifying the facial-animation target.
    pub name: Cow<'a, str>,
    /// Model-owned declaration of the external facial-animation resource.
    pub resource: EffectResourceId,
}
impl ValidateLinks for FaceEffect<'_> {
    fn visit_links(&self, visitor: &mut dyn FnMut(Link)) {
        self.resource.visit_links(visitor);
    }
}
/// Genuinely model-wide Warcraft III authoring controls.
#[derive(Clone, Debug, PartialEq, IntoOwned)]
pub struct ModelMetadata<'a> {
    /// Authored model name.
    pub name: Cow<'a, str>,
    /// Authored model bounding volume, when supplied.
    pub bounds: Option<Bounds>,

    /// External animation-file resource.
    pub animation_file: Cow<'a, str>,
    /// Sequence transition blend duration in seconds.
    pub blend_time: f64,
    /// Named external face-animation resources.
    pub face_effects: Vec<FaceEffect<'a>>,
}
impl ValidateLinks for ModelMetadata<'_> {
    fn visit_links(&self, visitor: &mut dyn FnMut(Link)) {
        for effect in &self.face_effects {
            effect.visit_links(visitor);
        }
        if self.bounds.is_some_and(|bounds| bounds.validate().is_err()) {
            visitor(Link::InvalidValue);
        }
        if !self.blend_time.is_finite() || self.blend_time < 0. {
            visitor(Link::InvalidValue);
        }
    }
}

impl Default for ModelMetadata<'_> {
    fn default() -> Self {
        Self {
            name: Cow::Borrowed(""),
            bounds: Some(Bounds::default()),
            animation_file: Cow::Borrowed(""),
            blend_time: 0.,
            face_effects: Vec::new(),
        }
    }
}
