//! Handy fork: the fork's own switches, and the values its parts hand each other while the game
//! runs. Plain atomics, so every crate that draws or generates far terrain reads them without a
//! lock and without knowing who set them:
//! - the switches are the Handy page's (sunrise-client's `handy_settings.rs`, kept in
//!   `sunrise-handy.txt`);
//! - the live values are set each frame by the game (sunrise-client-gameplay's
//!   `game/handy/far_view.rs`) and read by far terrain (sunrise-client-render's `lod/handy.rs`),
//!   the generator's far decoration (sunrise-sim's `vanillagen/lod.rs`) and the far terrain
//!   pages (sunrise-sim's `save/handy_lod.rs`).
//!
//! Defaults keep the game as it was before each switch existed, but for the fixes that cost
//! nothing on the GPU (`END_ISLANDS_FINE`, `GENTLE_REFRESH`).
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU32, AtomicU64, Ordering};

const R: Ordering = Ordering::Relaxed;

// ---- The Handy page's switches ----

/// How far the End's far terrain reaches, as a multiple of the LOD Distance slider: 4 or 8, or 0
/// for as far as far terrain plans (`lod_data::MAX_CHUNKS`, 131,072 blocks).
pub static END_REACH: AtomicU8 = AtomicU8::new(4);
/// How far the End's far terrain reaches, in chunks (the Handy page's slider, any number from
/// `END_REACH_MIN` to `lod_data::MAX_CHUNKS`); it replaced `END_REACH`'s multiples.
pub static END_REACH_CHUNKS: AtomicU32 = AtomicU32::new(2048);
pub const END_REACH_MIN: u32 = 16;
/// The End's far terrain detail: 0 Normal, 1 High, 2 Ultra, 4 Extreme, 3 Auto (held near
/// `AUTO_TARGET_MS`). Extreme also generates the End's far chunks in full (`detail_level`).
pub static END_QUALITY: AtomicU8 = AtomicU8::new(0);
/// Far terrain one step finer where the camera looks (a wide cone), as before behind it.
pub static FOCUS: AtomicBool = AtomicBool::new(false);
/// Standing still a moment (or zooming) makes far terrain finer, until the player moves again.
pub static LOOKOUT: AtomicBool = AtomicBool::new(false);
/// How much finer a zoom may make far terrain where it looks (`lod_data::ZoomAim`): 3 is
/// Sunrise's own cap (`MAX_ZOOM_BOOST`), up to 64 for the fork's 64x zoom ([`ZOOM_AIM`]: its
/// cone is what the zoomed view sees, so a boost as large as the zoom keeps far terrain's cells
/// as small on screen as unzoomed).
pub static ZOOM_BOOST: AtomicU8 = AtomicU8::new(3);
/// Far terrain from the world's saved chunks at every distance (sunrise-sim's `handy_lod.rs`).
pub static FAR_SAVED: AtomicBool = AtomicBool::new(true);
/// In the End, far terrain's chunks are generated in full (chorus, small islands, End cities)
/// farther out than Sunrise does it, and kept for the next time (`END_DETAIL_LEVEL`).
pub static END_SEED_DETAIL: AtomicBool = AtomicBool::new(false);
/// In the End, a far cell wider than `END_FINE_FROM` blocks is the union of four samples, not
/// one: small islands far away no longer drop out or flicker as the view moves.
pub static END_ISLANDS_FINE: AtomicBool = AtomicBool::new(true);
/// A light haze over the farthest far terrain while Sunrise's own fog is off: depth, and no hard
/// edge where far terrain ends.
pub static HAZE: AtomicBool = AtomicBool::new(false);
/// Battery mode: 40 frames a second at most, and far terrain a step coarser.
pub static BATTERY: AtomicBool = AtomicBool::new(false);
/// More cores for far terrain: more far decoration threads while the player stands still
/// (`decoration_threads`), and more sampling and meshing threads from the next world on
/// (`lod_threads`), so far terrain loads faster.
pub static DECORATION_BOOST: AtomicBool = AtomicBool::new(false);
/// New far terrain pages reach far terrain a few at a time, not all in one frame.
pub static GENTLE_REFRESH: AtomicBool = AtomicBool::new(true);
/// Hold 60 fps: far terrain is made coarser while it plans more tiles than a phone lists in a
/// frame (sunrise-client-gameplay's `far_view.rs`, `TILES_HIGH`). Off by default: it changes
/// the picture when it steps in.
pub static HOLD_FPS: AtomicBool = AtomicBool::new(false);
/// End Quality Maximum's full-detail radius (blocks), 0 without it: every far tile within it is
/// planned down to single blocks (`lod/handy.rs`).
pub static FULL_RADIUS: AtomicU32 = AtomicU32::new(0);

// ---- Live values, set by the game each frame ----

/// The camera is in the End.
pub static IN_END: AtomicBool = AtomicBool::new(false);
/// Extra far terrain detail over the whole view, in quarter steps (each step a fourth of a
/// doubling of the distance where a tile splits): quality, Auto, lookout, battery together.
pub static FINER: AtomicU8 = AtomicU8::new(0);
/// Fewer far terrain detail in quarter steps (battery mode).
pub static COARSER: AtomicU8 = AtomicU8::new(0);
/// The view's yaw rounded to `FOCUS_STEP` degrees, `NO_FOCUS` when `FOCUS` is off.
pub static FOCUS_YAW: AtomicI32 = AtomicI32::new(NO_FOCUS);
pub const NO_FOCUS: i32 = i32::MIN;
/// The player stands still (for `DECORATION_BOOST`).
pub static STILL: AtomicBool = AtomicBool::new(false);
/// A far view sweep runs (Vorrendern's "nur Fernsicht"): far decoration takes every thread it has.
pub static SWEEP: AtomicBool = AtomicBool::new(false);

// ---- Status, for the Handy page ----

/// Auto's current step (0..=`AUTO_MAX`), shown on the page.
pub static AUTO_STEP: AtomicU8 = AtomicU8::new(0);
/// The far terrain pages of the dimension sampled last, in bytes; `u64::MAX` unknown.
pub static FAR_STORE_BYTES: AtomicU64 = AtomicU64::new(u64::MAX);
/// The page asked to delete those pages; the pages' builder does it and clears the flag.
pub static FAR_STORE_DELETE: AtomicBool = AtomicBool::new(false);
/// The last frames' GPU time, in hundredths of a millisecond (shown on the page).
pub static GPU_CENTI_MS: AtomicU32 = AtomicU32::new(0);

/// Auto aims for this GPU time a frame: 60 frames a second leave 16.7 ms, the rest is headroom.
pub const AUTO_TARGET_MS: f32 = 12.0;
/// Auto's steps go from 0 (Normal) up to this one, a step past Extreme (measured 2026-12-09: the
/// End at 8, 2.1 million far quads, cost the Xclipse 550 about 8.5 ms a frame; at 11 the CPU
/// listing 28k tiles fell to 30 fps).
pub const AUTO_MAX: u8 = 10;
/// End Quality Extreme.
pub const EXTREME: u8 = 4;
/// End Quality Maximum: single blocks everywhere within `MAXIMUM_CHUNKS` (or the End Reach,
/// when that is less), Extreme beyond.
pub const MAXIMUM: u8 = 5;
/// Maximum's full-detail radius at most, in chunks: about 20,000 single-chunk tiles, what the
/// phone still lists at 60 fps.
pub const MAXIMUM_CHUNKS: u32 = 80;
/// Degrees the focus yaw is rounded to: turning a little does not plan far terrain again.
pub const FOCUS_STEP: i32 = 30;
/// Half the focus cone, in degrees: more than the screen's, so a turn finds it ready.
pub const FOCUS_HALF_ANGLE: f64 = 70.0;
/// The focus cone's extra detail, in quarter steps (a whole step: twice the distance).
pub const FOCUS_FINER: u8 = 4;
/// In the End with `END_SEED_DETAIL`, tiles up to this level have their chunks generated in full:
/// cells up to 16 blocks, out to about 8,000 blocks at Full far detail (Sunrise: level 2).
pub const END_DETAIL_LEVEL: u8 = 4;
/// End cells wider than this many blocks take four samples (`END_ISLANDS_FINE`).
pub const END_FINE_FROM: i32 = 32;

pub fn on(flag: &AtomicBool) -> bool {
    flag.load(R)
}
pub fn set(flag: &AtomicBool, value: bool) {
    flag.store(value, R);
}
pub fn get(value: &AtomicU8) -> u8 {
    value.load(R)
}
pub fn put(value: &AtomicU8, to: u8) {
    value.store(to, R);
}

/// What far terrain's plan depends on beyond Sunrise's own inputs: a change plans it again.
pub fn plan_key() -> (u8, u8, i32, u64, u32) {
    (
        FINER.load(R),
        COARSER.load(R),
        FOCUS_YAW.load(R),
        ZOOM_AIM.load(R),
        FULL_RADIUS.load(R),
    )
}

/// The fork's zoom, settled (sunrise-client-gameplay's `game/handy/zoom.rs`): where it looks
/// and how much finer far terrain gets there ([`pack_zoom_aim`]), 0 for none. Unlike Sunrise's
/// `ZoomAim`, a flat wedge from the camera to the horizon, this is the narrow cone the zoomed
/// view really sees, up and down too: from 8,000 blocks up at 64x it is a few hundred blocks of
/// ground, refined down to single blocks, and the rest of far terrain stays as it was.
pub static ZOOM_AIM: AtomicU64 = AtomicU64::new(0);
/// Ground height the zoom's cone is aimed at, and how far above or below it terrain may lie.
const ZOOM_GROUND_Y: f64 = 64.0;
const ZOOM_GROUND_SLACK: f64 = 160.0;

/// Marks a ground aim ([`pack_ground_aim`]) apart from a cone ([`pack_zoom_aim`]).
const GROUND: u64 = 1 << 63;

/// `ZOOM_AIM`'s value for a view whose centre meets the ground: the spot it looks at and the
/// circle around it the zoomed view covers. It doesn't change while the camera moves toward the
/// spot (a fall while zooming at it), so far terrain isn't planned again all the way down: the
/// circle's radius goes in steps of a half power of two.
pub fn pack_ground_aim(x: f64, z: f64, radius: f64, boost: u32) -> u64 {
    let step = (radius.max(16.0).log2() * 2.0).ceil().clamp(8.0, 60.0);
    let grid = 2f64.powf(step / 2.0) / 4.0;
    let snap = |v: f64| ((v / grid).round() * grid / 16.0).clamp(-32_000.0, 32_000.0) as i16;
    u64::from(snap(x) as u16)
        | u64::from(snap(z) as u16) << 16
        | (step as u64) << 32
        | u64::from(boost.clamp(2, 255)) << 48
        | GROUND
}

/// `ZOOM_AIM`'s value for a view along the ground (its centre meets none in reach): the view's
/// yaw and pitch (degrees, vanilla's), the cone's half-angle, the boost, and the camera's height.
pub fn pack_zoom_aim(yaw: f32, pitch: f32, half: f32, boost: u32, camera_y: f64) -> u64 {
    let yaw = ((yaw + 180.0).rem_euclid(360.0) - 180.0) * 10.0;
    let pitch = pitch.clamp(-90.0, 90.0) * 10.0;
    let half = (half * 100.0).clamp(1.0, 65_535.0);
    let boost = boost.clamp(2, 255);
    let y = (camera_y / 128.0).round().clamp(-63.0, 63.0) as i8;
    u64::from(yaw.round() as i16 as u16)
        | u64::from(pitch.round() as i16 as u16) << 16
        | u64::from(half.round() as u16) << 32
        | u64::from(boost) << 48
        | u64::from(y as u8 & 0x7f) << 56
}

/// Far terrain plans again when the camera's height above the world crosses a step: 32 blocks
/// near the top, a sixteenth of the height (in powers of two) farther up. Sunrise's 32 all the
/// way planned it again three times a second in a fall from 6,000 blocks, each a hitch.
pub fn elevation_step(elevation: f64) -> i32 {
    let elevation = elevation.max(0.0) as i32;
    let step = (elevation / 16).max(32) as u32;
    let step = step.next_power_of_two() as i32;
    elevation / step * step
}

/// How many times further a tile splits for the zoom `aim` ([`ZOOM_AIM`]): its boost where the
/// zoomed view looks, 1 elsewhere. The tile's centre is `dx`, `dz` blocks from the camera,
/// `camera` its position, and `radius` covers it.
pub fn zoom_boost_at(aim: u64, camera: [i32; 2], dx: f64, dz: f64, radius: f64) -> i64 {
    if aim == 0 {
        return 1;
    }
    let boost = (aim >> 48 & 0xff) as i64;
    if aim & GROUND != 0 {
        let x = f64::from((aim & 0xffff) as u16 as i16) * 16.0;
        let z = f64::from((aim >> 16 & 0xffff) as u16 as i16) * 16.0;
        let circle = 2f64.powf((aim >> 32 & 0xff) as f64 / 2.0);
        let (tx, tz) = (f64::from(camera[0]) + dx - x, f64::from(camera[1]) + dz - z);
        return if (tx * tx + tz * tz).sqrt() <= circle + radius {
            boost
        } else {
            1
        };
    }
    let yaw = f64::from((aim & 0xffff) as u16 as i16) / 10.0;
    let pitch = f64::from((aim >> 16 & 0xffff) as u16 as i16) / 10.0;
    let half = f64::from((aim >> 32 & 0xffff) as u16) / 100.0;
    let camera_y = f64::from((((aim >> 56) as u8) << 1) as i8 >> 1) * 128.0;
    let (yaw, pitch) = (yaw.to_radians(), pitch.to_radians());
    // Vanilla's view vector: yaw 0 looks toward +z, pitch down is positive.
    let dir = [
        -yaw.sin() * pitch.cos(),
        -pitch.sin(),
        yaw.cos() * pitch.cos(),
    ];
    let dy = ZOOM_GROUND_Y - camera_y;
    let flat = (dx * dx + dz * dz).sqrt();
    let len = (flat * flat + dy * dy).sqrt();
    if len <= radius + ZOOM_GROUND_SLACK {
        return boost;
    }
    let cos = ((dx * dir[0] + dy * dir[1] + dz * dir[2]) / len).clamp(-1.0, 1.0);
    // The tile's own size, and the terrain's height above or below the ground it is aimed at,
    // widen the cone, so a tile on its edge counts in.
    let widen = (radius / len).min(1.0).asin() + (ZOOM_GROUND_SLACK / len).min(1.0).asin();
    if cos.acos() <= half.to_radians() + widen {
        boost
    } else {
        1
    }
}

/// The distance where a tile splits, `split`, with the fork's extra detail: `finer` quarter steps
/// finer (a whole step doubles it), `coarser` quarter steps coarser.
pub fn scaled(split: i64, finer: u8, coarser: u8) -> i64 {
    let steps = i32::from(finer) - i32::from(coarser);
    if steps == 0 {
        return split;
    }
    let factor = 2f64.powf(f64::from(steps) / 4.0);
    (split as f64 * factor).round() as i64
}

/// Whether a tile whose centre lies `dx`, `dz` blocks from the camera, `radius` blocks across,
/// is in the focus cone around `yaw` (degrees, vanilla's: 0 looks toward +z).
pub fn in_focus(yaw: i32, dx: f64, dz: f64, radius: f64) -> bool {
    let distance = (dx * dx + dz * dz).sqrt();
    if distance <= radius {
        return true;
    }
    let radians = f64::from(yaw).to_radians();
    let dir = [-radians.sin(), radians.cos()];
    let cos = (dx * dir[0] + dz * dir[1]) / distance;
    // The tile's own angular size widens the cone, so one on its edge counts in.
    let widen = (radius / distance).min(1.0).asin();
    let half = FOCUS_HALF_ANGLE.to_radians() + widen;
    cos >= half.min(std::f64::consts::PI).cos()
}

/// How much finer a zoom may make far terrain (`ZoomAim`), `cap` Sunrise's own.
/// Sunrise's own wide wedge (the spyglass) stays near its cap: its tiles grow with the square.
pub fn zoom_boost_cap(cap: i32) -> i32 {
    i32::from(ZOOM_BOOST.load(R)).clamp(cap, 5)
}

/// The coarsest far tile level whose chunks are generated in full, Sunrise's `default` but in the
/// End with `END_SEED_DETAIL`.
pub fn detail_level(default: u8) -> u8 {
    if !IN_END.load(R) {
        default
    } else if END_QUALITY.load(R) == MAXIMUM {
        // Every tile within the full-detail radius is single chunks: generated in full.
        default.max(END_DETAIL_LEVEL + 1)
    } else if END_QUALITY.load(R) == EXTREME {
        default.max(END_DETAIL_LEVEL + 1)
    } else if END_SEED_DETAIL.load(R) {
        default.max(END_DETAIL_LEVEL)
    } else {
        default
    }
}

/// Far decoration threads that may work now, of `threads` started, `default` Sunrise's count: all
/// of them during a sweep, half the cores while standing still with `DECORATION_BOOST`.
pub fn decoration_active(default: usize, threads: usize) -> usize {
    let active = if SWEEP.load(R) {
        threads
    } else if DECORATION_BOOST.load(R) && STILL.load(R) {
        default.max(threads / 2)
    } else {
        default
    };
    active.min(threads)
}

/// Far terrain's sampling or meshing threads, `default` Sunrise's count for `cores`: with
/// `DECORATION_BOOST`, a third of the cores each (Sunrise keeps them under half together, for
/// the frame's sake; a phone's 60 fps leave room).
pub fn lod_threads(default: usize, cores: usize) -> usize {
    if DECORATION_BOOST.load(R) {
        default.max(cores / 3).max(1)
    } else {
        default
    }
}

/// Far decoration threads to start, `default` Sunrise's count for `cores`: enough for a sweep.
pub fn decoration_threads(default: usize, cores: usize) -> usize {
    default.max(cores.saturating_sub(1)).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_step_doubles_the_split_distance() {
        assert_eq!(scaled(100, 0, 0), 100);
        assert_eq!(scaled(100, 4, 0), 200);
        assert_eq!(scaled(100, 0, 4), 50);
        assert_eq!(scaled(100, 2, 0), 141);
    }

    #[test]
    fn a_ground_aim_covers_its_circle_and_a_cone_its_direction() {
        let aim = pack_ground_aim(1000.0, -500.0, 300.0, 64);
        assert_eq!(zoom_boost_at(aim, [0, 0], 1000.0, -500.0, 8.0), 64);
        assert_eq!(zoom_boost_at(aim, [0, 0], -1000.0, -500.0, 8.0), 1);
        // The camera falling toward the spot keeps the same aim.
        assert_eq!(aim, pack_ground_aim(1001.0, -499.0, 290.0, 64));
        // Looking toward +x (yaw -90), level, from y 100.
        let cone = pack_zoom_aim(-90.0, 0.0, 2.0, 16, 100.0);
        assert_eq!(zoom_boost_at(cone, [0, 0], 5000.0, 0.0, 8.0), 16);
        assert_eq!(zoom_boost_at(cone, [0, 0], -5000.0, 0.0, 8.0), 1);
        assert_eq!(elevation_step(6000.0), 5632);
        assert_eq!(elevation_step(100.0), 96);
    }

    #[test]
    fn the_focus_cone_is_where_the_camera_looks() {
        // Yaw 0 looks toward +z.
        assert!(in_focus(0, 0.0, 1000.0, 16.0));
        assert!(!in_focus(0, 0.0, -1000.0, 16.0));
        assert!(in_focus(90, -1000.0, 0.0, 16.0));
        assert!(!in_focus(90, 1000.0, 0.0, 16.0));
        // Beside the camera a tile is always in.
        assert!(in_focus(0, 0.0, -10.0, 16.0));
    }
}
