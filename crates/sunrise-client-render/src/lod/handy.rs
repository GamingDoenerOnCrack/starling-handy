//! Handy fork: far terrain's detail falls off gently from where full-detail terrain ends, instead
//! of starting at Far Detail's coarsest cells right there. With Mobile, the tiles next to the
//! render distance had 8-block cells beside 1-block chunks: a seam you see at once. Here they
//! start as fine as Full (2-block cells there) and coarsen one step per doubling of the distance
//! until they reach the chosen Far Detail, so the far view stays as cheap as before.
use std::sync::OnceLock;

/// How many steps finer than Far Detail the tiles next to full-detail terrain are:
/// `HANDY_LOD_RAMP` (a line of `sunrise-args.txt`), 0 to 4; 0 is Sunrise as it is. 2 by default:
/// Mobile starts at Full, Reduced too.
fn ramp() -> u8 {
    static RAMP: OnceLock<u8> = OnceLock::new();
    *RAMP.get_or_init(|| {
        std::env::var("HANDY_LOD_RAMP")
            .ok()
            .and_then(|v| v.trim().parse::<u8>().ok())
            .map_or(2, |r| r.min(4))
    })
}

/// The coarseness a tile `distance` blocks away splits with, full-detail terrain reaching
/// `detail` chunks and Far Detail asking for `coarseness`: [`ramp`] steps finer up to twice the
/// full-detail distance, one step fewer for each doubling after that.
pub(super) fn coarseness_at(coarseness: u8, distance: i64, detail: i32) -> u8 {
    let mut finer = ramp();
    if finer == 0 || coarseness == 0 {
        return coarseness;
    }
    let mut band = i64::from(detail.max(2)) * 16 * 2;
    while finer > 0 && distance >= band {
        finer -= 1;
        band *= 2;
    }
    coarseness.saturating_sub(finer)
}

/// The distance where `key` splits, `threshold` Sunrise's (with the zoom's boost), with the
/// fork's extra detail (`sunrise_level::handy`): the End's quality, Auto, the lookout and battery
/// mode over the whole view, and the focus cone where the camera looks. Nothing of it unless one
/// is on: `handy::plan_key` is then (0, 0, NO_FOCUS) and the plan is Sunrise's.
pub(super) fn threshold(threshold: i64, key: super::TileKey, camera: [i32; 2]) -> i64 {
    use sunrise_level::handy as h;
    let (finer, coarser, yaw, zoom, full) = h::plan_key();
    // End Quality Maximum: single blocks within its radius, whatever the distance.
    if full > 0 && key.distance(camera) <= full as i32 {
        return i64::MAX / 4;
    }
    let mut finer = finer;
    let [ox, _, oz] = key.origin();
    let half = f64::from(key.size()) / 2.0;
    let dx = f64::from(ox) + half - f64::from(camera[0]);
    let dz = f64::from(oz) + half - f64::from(camera[1]);
    let radius = half * std::f64::consts::SQRT_2;
    if yaw != h::NO_FOCUS && h::in_focus(yaw, dx, dz, radius) {
        finer = finer.saturating_add(h::FOCUS_FINER);
    }
    // The fork's zoom: where the zoomed view looks, as fine as the zoom magnifies.
    let zoom = h::zoom_boost_at(zoom, camera, dx, dz, radius);
    h::scaled(threshold, finer, coarser).saturating_mul(zoom)
}

/// The coarsest tile level whose chunks are generated in full: Sunrise's `default`, deeper in the
/// End when the Handy page asks for it (`sunrise_level::handy::detail_level`).
pub(super) fn detail_level(default: u8) -> u8 {
    sunrise_level::handy::detail_level(default)
}

#[cfg(test)]
mod tests {
    use super::coarseness_at;

    #[test]
    fn mobile_starts_fine_and_coarsens_with_distance() {
        // Render distance 12: full detail to 192 blocks.
        assert_eq!(coarseness_at(2, 200, 12), 0);
        assert_eq!(coarseness_at(2, 383, 12), 0);
        assert_eq!(coarseness_at(2, 384, 12), 1);
        assert_eq!(coarseness_at(2, 768, 12), 2);
        assert_eq!(coarseness_at(2, 5000, 12), 2);
        assert_eq!(coarseness_at(0, 200, 12), 0);
        assert_eq!(coarseness_at(1, 200, 12), 0);
        assert_eq!(coarseness_at(1, 400, 12), 0);
        assert_eq!(coarseness_at(1, 800, 12), 1);
    }
}
