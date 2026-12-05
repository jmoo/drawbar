//! The synth section of an Electro 7 program: its header chunk and its data chunk.

#[drawbar_bits_derive::bitbody(17)]
pub struct SynthHeader {}

/// The synth's 67-byte data chunk.
#[drawbar_bits_derive::bitbody(67)]
pub struct SynthData {}
