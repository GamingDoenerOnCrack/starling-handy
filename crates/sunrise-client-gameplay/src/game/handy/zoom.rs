//! Handy fork: zoom without a mod. Holding C (a keyboard's, or the Zoom button's on the touch
//! controls, which presses C) zooms in four times; two fingers on the right half of the screen
//! pinch the zoom between 1x and 10x, and it stays where they leave it. The field of view eases
//! to the zoom, a finger's turn slows with it (`mobile_touch`), and far terrain sharpens where
//! the zoom looks (`lod_aim`).
//!
//! The state is process-wide (one game per process), so the game's structs stay as Sunrise has
//! them and a sync meets only the few lines that call in here.
use super::Screen;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Instant;
use winit::keyboard::KeyCode;

/// Holding the zoom key: at least this much.
const HOLD: f32 = 4.0;
/// The most a pinch zooms: from 50,000 blocks up, a block on the main island is about 20 pixels
/// and an Enderman about 12 (measured on the phone; at 512x it was 4).
const MAX: f32 = 2048.0;
/// A pinch's zoom grows with the fingers' spread to this power: two wide pinches reach `MAX`.
const PINCH_POWER: f32 = 2.0;
/// The narrowest field of view the zoom gives (degrees): `MAX` of a Quake Pro view.
const MIN_FOV: f32 = 0.02;
/// A pinch let go below this snaps back to no zoom.
const SNAP: f32 = 1.15;
/// How fast the view eases to the zoom: the share of the way left after a second.
const EASE_LEFT_PER_S: f32 = 1e-6;
/// The touch token the Zoom button sends (`key.keyboard.c`).
const TOKEN: &str = "key.keyboard.c";
/// A marker in the game folder: the Zoom button was added once, so a player who removes it
/// keeps it removed.
const BUTTON_ADDED: &str = "handy-zoom-button";

struct Pinch {
    fingers: HashMap<u64, [f32; 2]>,
    start_distance: f32,
    start_zoom: f32,
}

#[derive(Default)]
struct State {
    /// The Zoom button is held.
    touch_held: bool,
    /// Where pinching left the zoom: 1 when it isn't zoomed.
    pinch: f32,
    /// The zoom the view shows now, easing toward the target.
    shown: f32,
    last: Option<Instant>,
    /// Fingers on the right half that aren't on a control: the camera's, until a second one
    /// lands and the two become a pinch.
    free: HashMap<u64, [f32; 2]>,
    pinching: Option<Pinch>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| {
    Mutex::new(State {
        pinch: 1.0,
        shown: 1.0,
        ..State::default()
    })
});

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// A touch control's key going down or up (`android_custom_token_edge`): the Zoom button's.
pub(in crate::game) fn custom_token(token: &str, down: bool) {
    if token == TOKEN {
        state().touch_held = down;
    }
}

/// How much a finger's turn is scaled: slower while zoomed, so aiming stays steady.
pub(in crate::game) fn turn_scale() -> f32 {
    1.0 / state().shown.max(1.0)
}

/// Whether the view is zoomed in at all.
pub(in crate::game) fn zooming() -> bool {
    state().shown > 1.01
}

/// How much farther entities are drawn while zoomed (`view_scale`): twice the magnification, so
/// a zoomed Enderman shows as far as it would at twice its size on screen.
pub(in crate::game) fn entity_range_scale() -> f64 {
    let shown = f64::from(state().shown);
    if shown > 1.01 { shown * 2.0 } else { 1.0 }
}

/// How long a zoom's far terrain aim must stay the same before far terrain plans for it, and how
/// long it stays after the zoom ends.
const AIM_SETTLE: std::time::Duration = std::time::Duration::from_millis(400);
const AIM_KEEP: std::time::Duration = std::time::Duration::from_millis(800);

struct Aim {
    wanted: Option<sunrise_client::lod::ZoomAim>,
    since: Instant,
    applied: Option<sunrise_client::lod::ZoomAim>,
}
static AIM: Mutex<Option<Aim>> = Mutex::new(None);

/// The far terrain aim a zoom asks for, settled: Sunrise's `ZoomAim` changes with every frame of
/// the zoom easing in (its cone follows the field of view), and each change planned far terrain
/// again on the render thread, a 200 ms hitch at every zoom with many far tiles. The aim far
/// terrain gets now changes only once the wanted one stayed the same for `AIM_SETTLE`, and stays
/// `AIM_KEEP` after the zoom ends.
pub(in crate::game) fn settle_aim(
    wanted: Option<sunrise_client::lod::ZoomAim>,
) -> Option<sunrise_client::lod::ZoomAim> {
    let now = Instant::now();
    let mut guard = AIM.lock().unwrap_or_else(|e| e.into_inner());
    let aim = guard.get_or_insert_with(|| Aim {
        wanted,
        since: now,
        applied: None,
    });
    if aim.wanted != wanted {
        aim.wanted = wanted;
        aim.since = now;
    }
    let settle = if wanted.is_some() { AIM_SETTLE } else { AIM_KEEP };
    if aim.applied != wanted && now.duration_since(aim.since) >= settle {
        aim.applied = wanted;
    }
    aim.applied
}

/// The fork's zoom aim far terrain plans for (`sunrise_level::handy::ZOOM_AIM`): wanted, since
/// when, and applied.
static HANDY_AIM: Mutex<(u64, Option<Instant>, u64)> = Mutex::new((0, None, 0));
/// How long the fork's zoom aim stays after the zoom ends: a quick second zoom finds it ready.
const HANDY_AIM_KEEP: std::time::Duration = std::time::Duration::from_millis(2500);

/// About how many tiles a zoom may add to far terrain.
const ZOOM_TILES: f64 = 4_000.0;
/// Where a zoomed view's centre is taken to meet the ground (End islands, the Overworld's sea).
const GROUND_Y: f64 = 64.0;
/// Farthest a ground aim reaches; past it the view counts as along the ground.
const GROUND_REACH: f64 = 40_000.0;

/// The fork's zoom, as far terrain sees it: `Some((yaw, pitch, field of view, magnification,
/// camera))` while zoomed. Looking down, it is the circle of ground the zoomed view covers
/// around the spot it looks at, which stays put while the camera falls toward it; along the
/// ground, the cone the view covers (`sunrise_level::handy::zoom_boost_at`). Either is rounded
/// to a fraction of itself so panning slowly doesn't plan again each frame, and applies once it
/// held still for `AIM_SETTLE`. Far terrain plans for it alone; Sunrise's own wedge
/// (`lod_aim`) stays for the spyglass.
pub(in crate::game) fn handy_aim(view: Option<(f32, f32, f32, f32, [f64; 3])>) {
    use sunrise_level::handy as h;
    let wanted = view.map_or(0, |(yaw, pitch, fov, magnification, camera)| {
        // The view's half-diagonal: a phone's screen is about twice as wide as high.
        let half = f64::from(fov) * 1.25;
        let (yaw_r, pitch_r) = (f64::from(yaw).to_radians(), f64::from(pitch).to_radians());
        let down = pitch_r.sin();
        // No more boost than about `ZOOM_TILES` tiles take: the finest tiles there are the
        // distance over 16 times the boost and far terrain's own detail, and the ground the zoom
        // covers grows with its half-angle (at 8x from 3,000 blocks up, boost 8 at Extreme
        // planned 42,000 tiles).
        let detail = 2f64.powf(
            (f64::from(h::get(&h::FINER)) - f64::from(h::get(&h::COARSER))) / 4.0,
        );
        let room = (ZOOM_TILES / std::f64::consts::PI).sqrt() * down.max(0.25)
            / (16.0 * detail * half.to_radians().tan().max(1e-3));
        let boost = (magnification.round() as u32)
            .min(u32::from(h::get(&h::ZOOM_BOOST)))
            .min(room.max(1.0) as u32);
        if boost < 2 {
            return 0;
        }
        let height = camera[1] - GROUND_Y;
        if down > 0.05 && height > 0.0 {
            let slant = height / down;
            if slant < GROUND_REACH {
                let flat = slant * pitch_r.cos();
                let x = camera[0] - yaw_r.sin() * flat;
                let z = camera[2] + yaw_r.cos() * flat;
                let radius = slant * half.to_radians().tan() / down.max(0.25);
                return h::pack_ground_aim(x, z, radius, boost);
            }
        }
        let step = (fov * 0.25).clamp(0.2, 5.0);
        let round = |a: f32| (a / step).round() * step;
        h::pack_zoom_aim(round(yaw), round(pitch), half as f32 + step, boost, camera[1])
    });
    let now = Instant::now();
    let mut aim = HANDY_AIM.lock().unwrap_or_else(|e| e.into_inner());
    if aim.0 != wanted || aim.1.is_none() {
        aim.0 = wanted;
        aim.1 = Some(now);
    }
    let settle = if wanted != 0 { AIM_SETTLE } else { HANDY_AIM_KEEP };
    if aim.2 != wanted && aim.1.is_some_and(|t| now.duration_since(t) >= settle) {
        aim.2 = wanted;
        h::ZOOM_AIM.store(wanted, std::sync::atomic::Ordering::Relaxed);
    }
}

impl crate::game::ClientGame<'_> {
    /// The field of view `degrees` with the zoom applied, the zoom easing toward its target.
    pub(in crate::game) fn handy_zoom_fov(&self, degrees: f32) -> f32 {
        let key = self.client.screen == Screen::Playing
            && self.client.physical_keys.contains(&KeyCode::KeyC);
        let mut s = state();
        let held = key || s.touch_held;
        let target = if held { s.pinch.max(HOLD) } else { s.pinch };
        let now = Instant::now();
        let dt = s.last.map_or(0.0, |t| now.duration_since(t).as_secs_f32().min(0.25));
        s.last = Some(now);
        let keep = EASE_LEFT_PER_S.powf(dt);
        s.shown = target + (s.shown - target) * keep;
        if (s.shown - target).abs() < 0.001 {
            s.shown = target;
        }
        (degrees / s.shown.max(1.0)).clamp(MIN_FOV, 179.0)
    }

    /// Two fingers on the right half of the screen pinch the zoom. True when the touch is the
    /// pinch's, and the controls never see it; the first finger, the camera's until then, is
    /// let go there first.
    #[cfg(target_os = "android")]
    pub(in crate::game) fn handy_pinch_touch(
        &mut self,
        t: &winit::event::Touch,
        events: &dyn super::event_loop::EventLoopCtl,
        id: winit::window::WindowId,
    ) -> bool {
        use winit::event::TouchPhase;
        let playing = self.client.title.0.is_none()
            && self.client.screen == Screen::Playing
            && !self.pause
            && self.client.mobile.controls.editor.is_none();
        let p = [t.location.x as f32, t.location.y as f32];
        let mut guard = state();
        let s = &mut *guard;
        match t.phase {
            TouchPhase::Started => {
                if !playing || s.pinching.is_some() {
                    return false;
                }
                let [w, h] = self.touch_size();
                let n = [p[0] / w.max(1) as f32, p[1] / h.max(1) as f32];
                if n[0] < 0.5 || self.client.mobile.controls.control_at_point(n) {
                    return false;
                }
                let Some((&first, &at)) = s.free.iter().next() else {
                    s.free.insert(t.id, p);
                    return false;
                };
                s.free.remove(&first);
                let start_distance = distance(at, p).max(1.0);
                let start_zoom = s.shown.max(1.0);
                s.pinching = Some(Pinch {
                    fingers: HashMap::from([(first, at), (t.id, p)]),
                    start_distance,
                    start_zoom,
                });
                drop(guard);
                // The first finger was the camera's: it lets go now, or the view keeps turning.
                let mut cancel = t.clone();
                cancel.id = first;
                cancel.phase = TouchPhase::Cancelled;
                cancel.location = winit::dpi::PhysicalPosition::new(f64::from(at[0]), f64::from(at[1]));
                self.mobile_touch(&cancel, events, id);
                true
            }
            TouchPhase::Moved => {
                if let Some(pinch) = s.pinching.as_mut()
                    && pinch.fingers.contains_key(&t.id)
                {
                    pinch.fingers.insert(t.id, p);
                    if pinch.fingers.len() == 2 {
                        let mut at = pinch.fingers.values();
                        let (a, b) = (*at.next().unwrap(), *at.next().unwrap());
                        let spread = distance(a, b) / pinch.start_distance;
                        let zoom = pinch.start_zoom * spread.powf(PINCH_POWER);
                        s.pinch = zoom.clamp(1.0, MAX);
                    }
                    return true;
                }
                if let Some(at) = s.free.get_mut(&t.id) {
                    *at = p;
                }
                false
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if let Some(pinch) = s.pinching.as_mut()
                    && pinch.fingers.remove(&t.id).is_some()
                {
                    if pinch.fingers.is_empty() {
                        s.pinching = None;
                        if s.pinch < SNAP {
                            s.pinch = 1.0;
                        }
                    }
                    return true;
                }
                s.free.remove(&t.id);
                false
            }
        }
    }

    /// Once: a Zoom button on the touch controls, which presses C while held.
    #[cfg(target_os = "android")]
    pub(in crate::game) fn handy_zoom_button(&mut self) {
        let marker = Self::game_dir().join(BUTTON_ADDED);
        let controls = &mut self.client.mobile.controls.settings;
        if marker.exists() || controls.custom_buttons.iter().any(|b| b.key == TOKEN) {
            return;
        }
        let index = controls.custom_buttons.len();
        let mut button = sunrise_client::android_controls::CustomButton::new(TOKEN.into(), index);
        button.custom_label = "Zoom".into();
        for place in &mut button.layouts {
            place.center = [0.80, 0.42];
            place.size = 0.09;
            place.icon_id = 6;
        }
        controls.custom_buttons.push(button);
        self.client.settings.touch = self.client.mobile.controls.settings.clone();
        if let Err(e) = self.client.mobile.controls.settings.save() {
            log::warn!("Handy: Zoom-Knopf speichern: {e}");
        }
        let _ = std::fs::write(&marker, "Zoom-Knopf einmal angelegt (Handy-Fork)\n");
    }
}
