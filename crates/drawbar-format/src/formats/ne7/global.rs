//! The program-wide chunk of an Electro 7 program: 33 bytes, a length byte and 32 of payload.

#[drawbar_bits_derive::bitbody(33)]
pub struct Global {}
