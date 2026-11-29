//! The stroke codec: how one recorded note's frames are coded into blocks.
//!
//! A stroke's audio is [`Stroke::blocks`](super::Stroke::blocks) back-to-back
//! blocks of [`BLOCK_WORDS`] × 2 × channels bytes. Each opens with one big-endian
//! u16 header and then carries big-endian u16 words of packed residuals:
//!
//! ```text
//! bits 0..4   the residual field width in bits
//! bits 5..7   the backward-difference order, 0..=4
//! bits 8..15  a per-block attenuation statistic, in dB against a full scale of
//!             8192; it is not a gain to apply
//! ```
//!
//! ⚠️ The packing is low-bit-first: global bit `b` is bit `b % 16` of word `b / 16`,
//! counting that word's least significant bit as bit 0. Fields are two's complement,
//! they cross word boundaries freely, and on a stereo stroke consecutive fields
//! alternate channels. Reading the residuals most-significant-bit first is structurally
//! plausible and reconstructs no signal.
//!
//! Each residual is the backward difference of its channel's frames at the block's
//! order, the finite-difference predictor [`nsmp`](crate::formats::nsmp) uses:
//!
//! ```text
//! r[n] = Σ_{j=0..order} (−1)^j C(order, j) · x[n−j]
//! ```
//!
//! where the frames before the first are the four samples the stroke's record carries,
//! oldest first.
//!
//! A block holds `⌊8 · (block bytes − 2) / (width · channels)⌋` frames, and its last
//! [`OVERLAP`] frames repeat as the first frames of the next block. A block owns only
//! the frames before that repeat. ⚠️ The history carried into the next block is the
//! four samples immediately before the repeat, not the four at the physical block end.
//! The owned frames sum to the frame count the record states, and the repeat is
//! bit-exact. The last block has no next block to repeat into, so its final [`OVERLAP`]
//! frames sit past the stroke's end.
//!
//! The packing and the predictor: Inferred from specimens; not confirmed on hardware.
//!
//! The frames play at [`RATE`], and a stroke owns all
//! `blocks × BLOCK_WORDS × 2 × channels` bytes the container gives it: a library whose
//! spans were moved at that size still plays. Confirmed on hardware.

use crate::formats::predictor;

/// u16 words in one block, per channel, the header included.
pub const BLOCK_WORDS: usize = 511;

/// Frames a block repeats from the one before it.
pub const OVERLAP: usize = 64;

/// Frames per second per channel. Confirmed on hardware.
pub const RATE: u32 = 35_002;

/// Highest backward-difference order a block header can ask for.
pub const MAX_ORDER: usize = predictor::MAX_ORDER;

/// Narrowest residual field a block header can express.
pub const MIN_WIDTH: u8 = 1;

/// Widest residual field written: one 16-bit word. The header's five width bits can
/// state more.
pub const MAX_WIDTH: u8 = 16;

/// Frames a block of `width` carries, including the [`OVERLAP`] it repeats. Wider
/// fields mean fewer frames, so choosing the width fixes the frame count.
pub fn block_frames(width: u8, block_bytes: usize, channels: usize) -> usize {
    8 * (block_bytes - 2) / (usize::from(width) * channels)
}
