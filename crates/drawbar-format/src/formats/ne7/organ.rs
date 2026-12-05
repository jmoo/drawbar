//! The organ section of an Electro 7 program: its header chunk and the two octave and two drawbar chunks.

#[drawbar_bits_derive::bitbody(17)]
pub struct OrganHeader {}

/// The 12-byte chunk that follows the organ's effects, placed twice.
#[drawbar_bits_derive::bitbody(12)]
pub struct OrganOctaves {}

/// The 17-byte drawbar chunk, placed twice: the panel holds two drawbar sets.
#[drawbar_bits_derive::bitbody(17)]
pub struct OrganDrawbars {}
