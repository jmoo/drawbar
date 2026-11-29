//! The finite-difference predictor the sample and piano codecs share.
//!
//! A stream states backward differences of some order, each against the samples before
//! it in its own channel:
//!
//! ```text
//! r[n] = Σ_{j=0..order} (−1)^j C(order, j) · x[n−j]
//! ```

/// Highest backward-difference order a header can ask for.
pub const MAX_ORDER: usize = 4;

/// `(−1)^j C(order, j)`, the coefficients of the `order`th backward difference, by
/// order.
pub(crate) const DIFFERENCE: [&[i64]; MAX_ORDER + 1] = [
    &[1],
    &[1, -1],
    &[1, -2, 1],
    &[1, -3, 3, -1],
    &[1, -4, 6, -4, 1],
];

/// `value` saturated to `i16`, adding one to `clipped` when it had to be clamped.
pub fn saturate_i16(value: i64, clipped: &mut usize) -> i16 {
    let narrow = value.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16;
    *clipped += usize::from(i64::from(narrow) != value);
    narrow
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_difference_row_annihilates_lower_powers_and_scales_its_own() {
        // Δ^n of k^m is 0 for m < n and n! for m = n, whatever k.
        for (order, row) in DIFFERENCE.iter().enumerate() {
            assert_eq!(row.len(), order + 1, "order {order}");
            let delta = |m: u32| -> i64 {
                row.iter()
                    .enumerate()
                    .map(|(j, &c)| c * (10 - j as i64).pow(m))
                    .sum()
            };
            for m in 0..order as u32 {
                assert_eq!(delta(m), 0, "order {order}, power {m}");
            }
            let factorial: i64 = (1..=order as i64).product();
            assert_eq!(delta(order as u32), factorial, "order {order}");
        }
    }
}
