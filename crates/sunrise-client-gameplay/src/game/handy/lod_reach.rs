//! Handy fork: far terrain under a camera high above the ground. The section search
//! (sunrise-client-render's `gfx/occlusion.rs` `propagate`, as vanilla's) reaches no section more
//! than the render distance below the camera, so from a few hundred blocks up the ground under it
//! is never drawn. Far terrain still left those columns out (they count as full detail,
//! `world_update.rs`'s covered set), and a hole opened under the camera with the sky in it. A
//! column whose highest blocks are out of that reach is left to far terrain now.
use std::sync::atomic::{AtomicI32, Ordering};
use sunrise_level::world::World;

/// The lowest section the search reached when the covered set was last built.
static LOWEST: AtomicI32 = AtomicI32::new(i32::MIN);

/// The lowest section (block y / 16) the search reaches from `camera_y` with `radius` chunks.
fn lowest(camera_y: f64, radius: i32) -> i32 {
    // Above every world's highest section the answer stays the same (nothing reached), so a
    // fall from high up doesn't build the covered set again every 16 blocks.
    ((camera_y.floor() as i32).div_euclid(16) - radius).min(TOP_SECTION)
}

/// A section above vanilla's highest blocks (y 384 and up): a reach starting there reaches none.
const TOP_SECTION: i32 = 24;

/// Whether the reach moved since the covered set was last built: it is built again then.
pub(in crate::game) fn reach_moved(camera_y: f64, radius: i32) -> bool {
    let now = lowest(camera_y, radius);
    LOWEST.swap(now, Ordering::Relaxed) != now
}

/// Whether full-detail terrain draws anything of column `x`, `z`: its highest section that is not
/// all air is in reach. A column not loaded counts as reached, as before.
pub(in crate::game) fn column_reached(
    world: &World,
    x: i32,
    z: i32,
    camera_y: f64,
    radius: i32,
) -> bool {
    let Some(chunk) = world.chunk_at(x, z) else {
        return true;
    };
    chunk
        .highest(0, |_| true)
        .is_some_and(|top| top.div_euclid(16) >= lowest(camera_y, radius))
}
