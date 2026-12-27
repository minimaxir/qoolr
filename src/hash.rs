//! Deterministic integer mixing shared by the encoder and decoder.

/// Mixes a short key into 64 well-distributed bits (SplitMix64 finalizer).
///
/// The layout of codes and the graph of their error correction are derived from this function, so
/// changing it changes the format.
pub(crate) fn mix(key: &[u64]) -> u64 {
    key.iter().fold(0, |state, &word| {
        let mut value = (state ^ word).wrapping_add(0x9e37_79b9_7f4a_7c15);
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_published_splitmix64_sequence() {
        assert_eq!(mix(&[0]), 0xe220_a839_7b1d_cdaf);
    }
}
