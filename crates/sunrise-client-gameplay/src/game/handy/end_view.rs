//! Handy fork: the End seen whole, as far as Voxy shows it on a PC. The End is mostly void, so
//! far terrain there costs little: its LOD Distance is a multiple of the slider's (End Reach on
//! the Handy page: 4 or 8 times), or as far as far terrain plans (`lod::MAX_CHUNKS`, 1024 chunks,
//! 16,384 blocks) with "Ganzes End", and the phone's cap (256 chunks,
//! `graphics::lod_distance_capped`) is not applied there. With 4 or 8 the slider still sets it:
//! higher for more of the outer islands, lower for less.
use sunrise_level::handy as h;

/// LOD Distance `distance` (the slider's) as the End, or another dimension, uses it.
pub(in crate::game) fn distance(distance: u32, end: bool) -> u32 {
    if !end || distance == 0 {
        return distance;
    }
    match h::get(&h::END_REACH) {
        0 => sunrise_client::lod::MAX_CHUNKS,
        scale => distance
            .saturating_mul(u32::from(scale))
            .min(sunrise_client::lod::MAX_CHUNKS),
    }
}
