//! One piano layer's stored state: model, keyboard zone, octave, timbre and the
//! acoustic options.
//!
//! ⚠️ A layer's enable and volume are not in this block. The file packs them with the
//! other layers' (a bit apart and 31 bits apart), so they stay on the owning body. This
//! block is the part that repeats at a whole-byte stride.

use crate::components::{
    KbTouchStage4, KbZoneStage4, NoneTo3, OctaveShiftNibble, PianoRef, PianoTypeStage4, Selector,
};
#[drawbar_bits_derive::bitbody(9)]
pub struct PianoLayer {
    #[bits(0..=3)]
    pub kb_zones: KbZoneStage4,
    #[bits(4..=7)]
    pub octave_shift: OctaveShiftNibble,
    #[bits(8..=8)]
    pub pitch_stick_enabled: bool,
    #[bits(9..=9)]
    pub sustain_pedal_enabled: bool,
    #[bits(10..=12)]
    pub piano_type: PianoTypeStage4,
    #[bits(13..=17)]
    pub model_slot: Selector<5>,
    #[bits(18..=19)]
    pub model_variation: Selector<2>,
    #[bits(20..=51)]
    pub model_id: PianoRef,
    #[bits(52..=52)]
    pub soft_rel_enabled: bool,
    #[bits(53..=53)]
    pub string_res_enabled: bool,
    #[bits(54..=54)]
    pub pedal_noise_enabled: bool,
    #[bits(55..=56)]
    pub touch: KbTouchStage4,
    #[bits(57..=58)]
    pub unison_level: NoneTo3,
    #[bits(59..=60)]
    pub dyn_comp: NoneTo3,
    /// The timbre setting, as the panel's LEDs show it.
    ///
    /// ⚠️ What a value means depends on `piano_type`. On an Electric: 0 none, 1 Soft,
    /// 2 Mid, 3 Bright, 4 Dyno 1, 5 Dyno 2. On a Clav: 0 none, 1 Soft, 2 Mid, 3 Dyno 2,
    /// 4 Bright, 5 Bright and Soft, 6 Dyno 1, 7 all three.
    #[bits(62..=64)]
    pub timbre: Selector<3>,
}
