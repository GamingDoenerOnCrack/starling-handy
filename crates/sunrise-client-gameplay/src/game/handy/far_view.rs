//! Handy fork: far terrain's live inputs, set each frame from the Handy page's switches
//! (`sunrise_level::handy`, sunrise-client's `handy_settings.rs`):
//! - End Quality: High and Ultra plan the End's far terrain finer; Auto moves between Normal and
//!   twice Ultra's distance to keep the GPU near `AUTO_TARGET_MS`, and steps down at once when the
//!   phone warns of heat (Android's thermal status and headroom), so 60 fps hold after a long run.
//!   It changes a step at a time and seldom: each change plans far terrain again;
//! - Lookout: standing still a moment, or zooming, makes far terrain finer until the player moves;
//! - Sharper where you look: the yaw, rounded, for the focus cone (`lod/handy.rs`);
//! - Battery mode: 40 fps at most and far terrain a step coarser;
//! - Distant haze: the fog's render distance band moved out to the far terrain's edge.
//!
//! The state is process-wide (one game per process), so the game's structs stay as Sunrise has
//! them and a sync meets only the few lines that call in here.
use std::sync::Mutex;
use std::time::{Duration, Instant};
use sunrise_level::handy as h;

/// How much of each frame's GPU time goes into the average (about a second at 60 fps).
const GPU_WEIGHT: f32 = 0.03;
/// Auto steps down when the average stays this far over the target this long.
const OVER_MS: f32 = 2.0;
const OVER_FOR: Duration = Duration::from_secs(3);
/// Auto steps up when the average stays this far under the target this long.
const UNDER_MS: f32 = 1.5;
const UNDER_FOR: Duration = Duration::from_secs(20);
/// At least this long between two steps of Auto.
const STEP_GAP: Duration = Duration::from_secs(6);
/// Android's thermal status from which Auto steps down (2: moderate), and the headroom (1.0 is
/// throttling) from which it no longer steps up, and steps down.
const HOT_STATUS: i32 = 2;
const WARM_HEADROOM: f32 = 0.75;
const HOT_HEADROOM: f32 = 0.9;
/// Standing still this long is a lookout.
const STILL_FOR: Duration = Duration::from_secs(2);
/// Moving less than this a frame (blocks, degrees) is standing still.
const STILL_MOVE: f64 = 0.02;
const STILL_TURN: f32 = 0.5;
/// High's, Ultra's and Extreme's extra detail, and the lookout's, in quarter steps
/// (`handy::scaled`: four double the distance where a tile splits).
const HIGH: u8 = 3;
const ULTRA: u8 = 6;
// Measured 2026-12-09 in the End (Xclipse 550): 8 is 2.1 million quads, ~10k tiles, 60 fps;
// 11 was 5.9 million quads, 28k tiles, and the CPU listing them took 14-40 ms a frame.
const EXTREME: u8 = 8;
const LOOKOUT: u8 = 2;
/// Battery mode: far terrain this many quarter steps coarser, and this frame cap.
const BATTERY_COARSER: u8 = 2;
/// 40: the display's 120 Hz paces 45 down to 40 anyway.
const BATTERY_FPS: u32 = 40;
/// The haze: from this share of far terrain's reach, thickest past its edge.
/// The far plane reaches this far past far terrain's reach (its tiles' corners, the camera's
/// height).
const DEPTH_MARGIN: f32 = 1.5;
const HAZE_START: f32 = 0.5;
const HAZE_END: f32 = 1.4;

struct State {
    gpu: f32,
    /// The CPU's share of a frame, averaged as `gpu`: far terrain's tiles cost it too.
    cpu: f32,
    auto: u8,
    over: Option<Instant>,
    under: Option<Instant>,
    stepped: Instant,
    position: [f64; 3],
    yaw: f32,
    still_since: Option<Instant>,
    /// The frame cap battery mode replaced, to give back when it is turned off.
    battery_fps: Option<u32>,
    /// Quarter steps far terrain is made coarser because it planned too many tiles, and when
    /// that last changed (`TILES_HIGH`).
    budget_cut: u8,
    budget_changed: Instant,
    budget_looked: Instant,
}

/// Far terrain plans at most about this many tiles before the fork's detail is turned down:
/// measured on the phone (Xclipse 550, 2026-12-09), 14,000 tiles left the CPU 6 ms a frame and
/// 28,000 to 42,000 took it to 14-40 ms (30-50 fps), whatever the quality setting asked for.
const TILES_HIGH: usize = 18_000;
/// ... and turned up again once the plan is under this many.
const TILES_LOW: usize = 9_000;
/// A step of the budget's cut, and how long between two.
const BUDGET_STEP: u8 = 2;
const BUDGET_DOWN_GAP: Duration = Duration::from_secs(2);
const BUDGET_UP_GAP: Duration = Duration::from_secs(12);

static STATE: Mutex<Option<State>> = Mutex::new(None);

impl crate::game::ClientGame<'_> {
    /// Each frame, after it was drawn: `gpu_ms` its GPU time when known.
    pub(in crate::game) fn handy_far_view_frame(&mut self, gpu_ms: Option<f32>, cpu_ms: Option<f32>) {
        let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let s = guard.get_or_insert_with(|| State {
            gpu: 0.0,
            cpu: 0.0,
            // Auto starts at Extreme's detail and steps down at once when a frame runs long.
            auto: EXTREME,
            over: None,
            under: None,
            stepped: now,
            position: [0.0; 3],
            yaw: 0.0,
            still_since: None,
            battery_fps: None,
            budget_cut: 0,
            budget_changed: now,
            budget_looked: now,
        });
        let in_world = self.client.title.0.is_none() && self.common.player.is_some();
        let end = in_world && self.end_skybox();
        h::set(&h::IN_END, end);

        if let Some(gpu) = gpu_ms.filter(|g| g.is_finite() && *g > 0.0) {
            s.gpu = if s.gpu <= 0.0 {
                gpu
            } else {
                s.gpu + (gpu - s.gpu) * GPU_WEIGHT
            };
            h::GPU_CENTI_MS.store(
                (s.gpu * 100.0) as u32,
                std::sync::atomic::Ordering::Relaxed,
            );
        }

        if let Some(cpu) = cpu_ms.filter(|c| c.is_finite() && *c > 0.0) {
            s.cpu = if s.cpu <= 0.0 {
                cpu
            } else {
                s.cpu + (cpu - s.cpu) * GPU_WEIGHT
            };
        }
        // Auto: one step at a time, seldom, and down at once when the phone gets hot.
        // The busier of GPU and CPU counts: many far tiles cost the CPU as much.
        let quality = h::get(&h::END_QUALITY);
        if quality == 3 && end {
            let system = self.system_sample();
            let hot = system.thermal_status.is_some_and(|t| t >= HOT_STATUS)
                || system.thermal_headroom.is_some_and(|t| t >= HOT_HEADROOM);
            let warm = hot || system.thermal_headroom.is_some_and(|t| t >= WARM_HEADROOM);
            let target = h::AUTO_TARGET_MS;
            let busy = s.gpu.max(s.cpu);
            let over = busy > target + OVER_MS;
            let under = s.gpu > 0.0 && busy < target - UNDER_MS && !warm;
            s.over = if over { s.over.or(Some(now)) } else { None };
            s.under = if under { s.under.or(Some(now)) } else { None };
            let may_step = now.duration_since(s.stepped) >= STEP_GAP;
            if may_step && s.auto > 0 && (hot || s.over.is_some_and(|t| now - t >= OVER_FOR)) {
                s.auto -= 1;
                s.stepped = now;
                s.over = None;
            } else if may_step && s.auto < h::AUTO_MAX && s.under.is_some_and(|t| now - t >= UNDER_FOR)
            {
                s.auto += 1;
                s.stepped = now;
                s.under = None;
            }
        }
        h::put(&h::AUTO_STEP, s.auto);
        let end_finer = match quality {
            1 => HIGH,
            2 => ULTRA,
            3 => s.auto,
            h::EXTREME | h::MAXIMUM => EXTREME,
            _ => 0,
        };

        // Lookout: still for a moment, or zooming.
        let (position, yaw) = match &self.common.player {
            Some(p) => (
                [p.position.x, p.position.y, p.position.z],
                self.common.yaw,
            ),
            None => (s.position, s.yaw),
        };
        let moved = (0..3).any(|i| (position[i] - s.position[i]).abs() > STILL_MOVE)
            || (yaw - s.yaw).abs() > STILL_TURN;
        s.position = position;
        s.yaw = yaw;
        if moved || !in_world {
            s.still_since = None;
        } else {
            s.still_since.get_or_insert(now);
        }
        let still = s.still_since.is_some_and(|t| now - t >= STILL_FOR);
        h::set(&h::STILL, still);
        let zooming = crate::game::client_side::handy_zoom::zooming();
        let lookout = if h::on(&h::LOOKOUT) && in_world && (still || zooming) {
            LOOKOUT
        } else {
            0
        };

        // Battery mode: far terrain coarser, and its frame cap (given back when turned off).
        let battery = h::on(&h::BATTERY);
        let finer = if end { end_finer } else { 0 }.saturating_add(lookout);
        h::put(&h::FINER, finer);
        // Maximum: single blocks out to its radius (the End Reach, at most `MAXIMUM_CHUNKS`).
        let full = if end && quality == h::MAXIMUM {
            h::END_REACH_CHUNKS
                .load(std::sync::atomic::Ordering::Relaxed)
                .min(h::MAXIMUM_CHUNKS)
                * 16
        } else {
            0
        };
        h::FULL_RADIUS.store(full, std::sync::atomic::Ordering::Relaxed);
        // The tile budget: any quality, Extreme too, is turned down while far terrain plans more
        // tiles than the phone lists in a frame, and back up once there is room again.
        if !h::on(&h::HOLD_FPS) {
            s.budget_cut = 0;
        } else if now.duration_since(s.budget_looked) >= Duration::from_millis(500) {
            s.budget_looked = now;
            let planned = self.client.lod.0.as_ref().map_or(0, |lod| lod.progress().0);
            let since = now.duration_since(s.budget_changed);
            if planned > TILES_HIGH && since >= BUDGET_DOWN_GAP && s.budget_cut < 16 {
                s.budget_cut += BUDGET_STEP;
                s.budget_changed = now;
            } else if planned < TILES_LOW && since >= BUDGET_UP_GAP && s.budget_cut > 0 {
                s.budget_cut -= 1;
                s.budget_changed = now;
            }
        }
        let coarser = if battery { BATTERY_COARSER } else { 0 } + s.budget_cut;
        h::put(&h::COARSER, coarser);
        let fps = &mut self.client.settings.max_fps;
        match (battery, s.battery_fps) {
            (true, None) => {
                s.battery_fps = Some(*fps);
                *fps = (*fps).min(BATTERY_FPS);
            }
            (false, Some(before)) => {
                if *fps == BATTERY_FPS.min(before) {
                    *fps = before;
                }
                s.battery_fps = None;
            }
            _ => {}
        }

        // The focus cone's direction, rounded so a small turn plans nothing again.
        let focus = if h::on(&h::FOCUS) && in_world {
            let step = h::FOCUS_STEP as f32;
            ((yaw / step).round() as i32 * h::FOCUS_STEP).rem_euclid(360)
        } else {
            h::NO_FOCUS
        };
        h::FOCUS_YAW.store(focus, std::sync::atomic::Ordering::Relaxed);
    }

    /// The far plane far terrain needs: its reach and a margin, 0 without it. Vanilla's covers
    /// four times the render distance or the cloud range (2,048 blocks at 128), so far terrain
    /// past it was cut off in a hard line (measured in the End, 2026-12-09: nothing past about
    /// 2,000 blocks at End Reach "Ganzes End").
    pub(in crate::game) fn handy_depth_far(&self) -> f32 {
        if self.client.lod.0.is_none() || self.client.title.0.is_some() {
            return 0.0;
        }
        // From high up the far edge is farther than the reach: by the camera's height too.
        let reach = f64::from(self.lod_distance()) * 16.0;
        let height = self
            .common
            .player
            .as_ref()
            .map_or(0.0, |p| p.position.y.abs());
        ((reach * reach + height * height).sqrt() * f64::from(DEPTH_MARGIN)) as f32
    }

    /// The fog's render distance band for the distant haze, `None` without it: from
    /// `HAZE_START` of far terrain's reach to `HAZE_END` of it.
    pub(in crate::game) fn handy_haze(&self) -> Option<(f32, f32)> {
        if !h::on(&h::HAZE) || self.client.lod.0.is_none() {
            return None;
        }
        let reach = self.lod_distance() as f32 * 16.0;
        (reach > 0.0).then_some((reach * HAZE_START, reach * HAZE_END))
    }
}
