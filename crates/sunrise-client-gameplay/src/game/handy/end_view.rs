//! Handy fork: the End seen whole, as far as Voxy shows it on a PC. The End is mostly void, so
//! far terrain there costs little: its LOD Distance is four times the slider's, up to the most
//! far terrain plans (`lod::MAX_CHUNKS`, 1024 chunks), and the phone's cap (256 chunks,
//! `graphics::lod_distance_capped`) is not applied there. The slider still sets it: higher for
//! more of the outer islands, lower for less.

/// How many times the slider's distance the End gets.
const SCALE: u32 = 4;

/// LOD Distance `distance` (the slider's) as the End, or another dimension, uses it.
pub(in crate::game) fn distance(distance: u32, end: bool) -> u32 {
    if end {
        distance
            .saturating_mul(SCALE)
            .min(sunrise_client::lod::MAX_CHUNKS)
    } else {
        distance
    }
}
