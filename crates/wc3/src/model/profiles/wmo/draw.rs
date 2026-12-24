//! Authoring controls owned by an individual world-surface draw.
use crate::model::{Bounds, Link, Texture, ValidateLinks};
/// Illumination class of a world-surface draw.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lighting {
    /// Blend interior and exterior illumination through the transition region.
    Transition,
    /// Use interior illumination.
    Interior,
    /// Use exterior illumination.
    #[default]
    Exterior,
    /// Authored illumination class whose behavior is unresolved.
    Unknown(u32),
}
/// Native shadow material selection alongside its opaque flags and inactive slot.
/// The draw's logical material identity remains authoritative; export updates the
/// selected slot while preserving the other bits and slot when possible.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShadowMaterialEncoding {
    /// Complete native batch flags, including the original large-material selector.
    pub flags: u8,
    /// Native sixteen-bit material slot.
    pub large_material: u16,
    /// Native eight-bit material slot.
    pub material: u8,
}
/// Purpose of an independently authored world-surface pass.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Pass {
    /// Color and illumination pass.
    #[default]
    Surface,
    /// Shadow pass with unresolved supplemental authored controls.
    Shadow {
        /// Five prefix controls with no established meanings.
        controls: [u16; 5],
        /// Two additional controls with no established meanings.
        supplemental: [u16; 2],
        /// Native selection representation and opaque flags.
        encoding: ShadowMaterialEncoding,
    },
}
/// Complete world-surface draw controls independent of batch record revisions.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DrawProperties {
    /// Purpose of this draw.
    pub pass: Pass,
    /// Illumination class for this draw.
    pub lighting: Lighting,
    /// Authored culling bounds when explicitly provided.
    pub bounds: Option<Bounds>,
    /// Optional baked-light texture resource.
    pub lightmap: Option<Texture>,
    /// Historical baked-light selector whose table interpretation remains unresolved.
    pub lightmap_selector: Option<u8>,
    /// Individual unresolved supplemental controls surrounding the draw selection.
    pub supplemental: [u16; 5],
    /// Historical alignment control whose meaning remains unresolved.
    pub alignment: u8,
}
impl ValidateLinks for DrawProperties {
    fn visit_links(&self, visitor: &mut dyn FnMut(Link)) {
        self.lightmap.visit_links(visitor);
        if self
            .bounds
            .as_ref()
            .is_some_and(|bounds| bounds.validate().is_err())
        {
            visitor(Link::InvalidValue);
        }
    }
}
