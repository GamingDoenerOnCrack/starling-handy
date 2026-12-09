//! Handy fork: Vorrendern. Select World's Vorrendern button (sunrise-client's `title/handy.rs`)
//! asks for a world and a radius; the world opens behind its loading screen, Sunrise's `/pregen`
//! runs as its console in the Overworld, the Nether and the End one after the other, and the world
//! saves and closes once all three are done. Meanwhile a loading screen of its own stands in for
//! the world (`handy_prerender_hud`): the world is never drawn, so the GPU rests and the phone's
//! cores go to the generation. Back (the pause menu) stops the run. Far terrain (LOD Distance) is
//! raised to the area afterwards, so what was generated also shows from afar, and the run waits
//! while the far terrain's pages of it are built (sunrise-sim's `save/handy_lod.rs`).
//!
//! "Nur Fernsicht" (`far_only`) runs no `/pregen`: far terrain's detail is generated for the
//! dimension the world opens in, within the radius around 0, 0, and kept for far terrain alone
//! (sunrise-sim's `handy_lod::sweep_start`): no chunk is saved, so it takes far less storage.
//!
//! The run is process-wide state of its own (one game per process), so the game's structs stay as
//! Sunrise has them and a sync meets only the few lines that call in here.
use super::Screen;
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};
use sunrise_client::hud::HudBatch;
use sunrise_gameplay_common::game::owner_link::{ControlRequest, OwnerRequest};

/// Once in the world, this long before the first task starts (spawn chunks and light settle).
const SETTLE: Duration = Duration::from_secs(3);
/// How often the progress is asked for.
const ASK_EVERY: Duration = Duration::from_secs(1);
/// How long the world may take to open.
const OPEN_LIMIT: Duration = Duration::from_secs(180);
/// The finished screen shows this long before the world closes.
const DONE_SHOWN: Duration = Duration::from_secs(3);
/// The longest the finished run waits for the far terrain's pages (Back closes it sooner).
const BUILD_LIMIT: Duration = Duration::from_secs(20 * 60);
/// The farthest LOD Distance the run sets on its own (chunks): beyond it a phone's GPU suffers.
const LOD_LIMIT: u32 = 128;

type Answer = (Vec<String>, Option<(bool, i32)>);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// The world is opening (the game's own loading screen).
    Opening,
    /// In the world since then: the next dimension's task starts after `SETTLE`.
    Settling(Instant),
    /// A task runs and its progress is asked for.
    Running,
    /// All done: the screen says so, then the world closes.
    Done(Instant),
    /// The world is closing; the run ends on the title screen.
    Closing,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Asked {
    Start,
    Status,
}

struct Step {
    name: &'static str,
    command: String,
}

struct Run {
    radius: u32,
    /// Far terrain's detail only (`handy_lod::sweep_start`), no `/pregen`.
    far_only: bool,
    steps: Vec<Step>,
    step: usize,
    phase: Phase,
    began: Instant,
    /// `--pregen` as it was: the run turns the command on for its world.
    pregen_before: bool,
    pending: Option<(Asked, Receiver<Answer>)>,
    last_ask: Instant,
    /// Since when the finished run waits for the far terrain's pages.
    building: Option<Instant>,
    /// The loading screen: its heading, the line under the bar, and the bar.
    title: String,
    detail: String,
    fraction: f32,
}

impl Run {
    fn heading(&self) -> String {
        format!(
            "Vorrendern: {} ({}/{})",
            self.steps[self.step].name,
            self.step + 1,
            self.steps.len()
        )
    }
}

static RUN: Mutex<Option<Run>> = Mutex::new(None);

fn run() -> MutexGuard<'static, Option<Run>> {
    RUN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether a run is on: the touch controls hide and take no finger meanwhile (perf_lab's
/// `perf_calibrating`). Never waits: the run's own frame may hold the lock.
pub(in crate::game) fn active() -> bool {
    match RUN.try_lock() {
        Ok(r) => r.is_some(),
        Err(TryLockError::WouldBlock) => true,
        Err(TryLockError::Poisoned(e)) => e.into_inner().is_some(),
    }
}

/// The three tasks: the Overworld around its spawn, the Nether an eighth as far (a Nether block
/// is eight of the Overworld's, so the same ground through portals), the End around its island as
/// far as the Overworld: its small islands and chorus show from afar only where they exist.
fn steps(radius: u32) -> Vec<Step> {
    let nether = (radius / 8).max(256);
    let end = radius;
    vec![
        Step {
            name: "Oberwelt",
            command: format!("pregen start {radius} circle"),
        },
        Step {
            name: "Nether",
            command: format!("execute in minecraft:the_nether run pregen start {nether} circle 0 0"),
        },
        Step {
            name: "End",
            command: format!("execute in minecraft:the_end run pregen start {end} circle 0 0"),
        },
    ]
}

/// "Pregenerating minecraft:overworld: 6093 of 12061 chunks (50.5%), 201.7 chunks/s, 30s left":
/// the line under the bar, and the bar.
fn progress(status: &str) -> Option<(String, f32)> {
    let rest = status.strip_prefix("Pregenerating ")?;
    let (_, numbers) = rest.split_once(": ")?;
    let percent = numbers
        .split_once('(')
        .and_then(|(_, p)| p.split_once('%'))
        .and_then(|(p, _)| p.trim().parse::<f32>().ok())
        .unwrap_or(0.0);
    let line = numbers
        .replace(" of ", " von ")
        .replace(" chunks/s", " Chunks/s")
        .replace(" chunks", " Chunks")
        .replace(" left", " übrig")
        .replace("unknown", "?");
    Some((line, percent / 100.0))
}

/// The reason the run holds the app in the foreground (`platform::keep_working`).
const SWEEP_REASON: &str = "handy-sweep";
/// An endless far terrain run's bar is full at far terrain's reach (blocks).
const FULL_REACH: f32 = 131_072.0;

/// `n` with dots between thousands: 12.566.345.
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    out
}

fn gigabytes(bytes: u64) -> String {
    if bytes == u64::MAX {
        "?".to_owned()
    } else {
        format!("{:.0} GB", bytes as f64 / 1e9)
    }
}

fn minutes(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

impl crate::game::ClientGame<'_> {
    /// Select World's Vorrendern with a radius: the world opens and the run begins.
    pub(in crate::game) fn handy_prerender_start(
        &mut self,
        folder: &str,
        radius: u32,
        far_only: bool,
    ) -> sunrise_client::Result<()> {
        if run().is_some() {
            log::warn!("Handy: Vorrendern läuft schon");
            return Ok(());
        }
        log::info!("Handy: Vorrendern {folder}, Radius {radius}, nur Fernsicht {far_only}");
        let pregen_before = self.common.options.pregen;
        // The world's server offers /pregen from its start (`sync_pregen_option`).
        self.common.options.pregen = true;
        let now = Instant::now();
        let steps = if far_only {
            vec![Step {
                name: "Fernsicht",
                command: String::new(),
            }]
        } else {
            steps(radius)
        };
        *run() = Some(Run {
            radius,
            far_only,
            steps,
            step: 0,
            phase: Phase::Opening,
            began: now,
            pregen_before,
            pending: None,
            last_ask: now,
            building: None,
            title: "Vorrendern".into(),
            detail: "Welt wird geöffnet …".into(),
            fraction: 0.0,
        });
        if let Err(e) = self.open_world(folder, None, None, false, None) {
            self.common.options.pregen = pregen_before;
            *run() = None;
            return Err(e);
        }
        Ok(())
    }

    /// Sends `command` to the world's console without waiting for it.
    fn handy_console(&self, command: &str) -> Option<Receiver<Answer>> {
        let server = self.client.integrated.as_ref()?;
        let (reply, answer) = sync_channel(1);
        server
            .tell(OwnerRequest::Control(ControlRequest::ConsoleCommand {
                command: command.to_owned(),
                reply,
            }))
            .then_some(answer)
    }

    /// The frame while a run holds the world: its loading screen, drawn in place of the world and
    /// the HUD. `None` when there is no run, or while the world opens or closes.
    pub(in crate::game) fn handy_prerender_hud(&self) -> Option<HudBatch> {
        if self.player.is_none() || self.client.title.0.is_some() {
            return None;
        }
        let (title, detail, fraction) = {
            let guard = RUN.try_lock().ok()?;
            let r = guard.as_ref()?;
            if matches!(r.phase, Phase::Opening | Phase::Closing) {
                return None;
            }
            (r.title.clone(), r.detail.clone(), r.fraction)
        };
        let renderer = self.client.renderer.0.as_ref()?;
        let mut hud = HudBatch::new(
            [renderer.config.width, renderer.config.height],
            self.client.settings.gui_scale_inputs(),
        );
        let atlas = &self.client.gui.atlas;
        let (w, h) = (hud.width, hud.height);
        sunrise_client::ui::menu_background(&mut hud, atlas, 0.0, 0.0, w, h, false);
        // A dark box behind the lines, so they read over any panorama.
        let (box_w, box_h) = (340.0_f32.min(w - 8.0), 104.0);
        hud.fill(
            atlas,
            ((w - box_w) / 2.0).floor(),
            (h / 2.0).floor() - 62.0,
            box_w,
            box_h,
            sunrise_client::hud::rgba(0, 0, 0, 170),
        );
        sunrise_client::level_loading::draw_progress(&mut hud, atlas, &title, fraction);
        let centered = |hud: &mut HudBatch, line: &str, y: f32, color: u32| {
            let tw = HudBatch::text_width(atlas, line);
            hud.text(atlas, line, ((w - tw) / 2.0).floor(), y, color, true);
        };
        let middle = (h / 2.0).floor();
        centered(&mut hud, &detail, middle - 28.0, u32::MAX);
        centered(
            &mut hud,
            "STOPP: Zurück-Geste. Alles Fertige bleibt gespeichert.",
            middle + 30.0,
            sunrise_client::hud::rgba(160, 160, 160, 255),
        );
        Some(hud)
    }

    /// Each frame: the run's next move.
    pub(in crate::game) fn handy_prerender_frame(&mut self) {
        let mut guard = run();
        let Some(r) = guard.as_mut() else {
            return;
        };
        let now = Instant::now();
        let on_title = self.client.title.0.is_some();
        let in_world = self.player.is_some() && !on_title && self.client.integrated.is_some();
        // The tasks report to the chat (their start, every few seconds, each status asked for);
        // the loading screen says it all, so the chat is cleared of them.
        if in_world
            && self
                .client
                .chat_ui
                .chat
                .recent_lines(1)
                .first()
                .is_some_and(|l| l.contains("regenerat"))
        {
            self.client.chat_ui.chat.clear();
        }
        // Back opens the pause menu, which would pause the world's server: the run stops there,
        // and the world saves and closes with what is done.
        let backed_out = in_world
            && matches!(r.phase, Phase::Settling(_) | Phase::Running)
            && (self.client.screen == Screen::Paused || self.pause);
        let mut end: Option<&'static str> = backed_out.then_some("abgebrochen");
        match r.phase {
            _ if end.is_some() => {}
            Phase::Opening => {
                if in_world {
                    r.phase = Phase::Settling(now);
                    r.title = r.heading();
                    r.detail = "Startet …".into();
                } else if now.duration_since(r.began) > OPEN_LIMIT {
                    end = Some("Welt ließ sich nicht öffnen");
                }
            }
            Phase::Settling(since) => {
                if !in_world {
                    end = Some("abgebrochen");
                } else if r.far_only && now.duration_since(since) >= SETTLE {
                    // Far terrain must have started in the dimension (LOD Distance on).
                    if sunrise_sim::save::handy_lod::sweep_start(r.radius) {
                        let dimension = sunrise_sim::save::handy_lod::sweep_dimension()
                            .unwrap_or_default();
                        log::info!("Handy: Fernsicht-Lauf {dimension}, Radius {}", r.radius);
                        // Running with the screen off or another app in front, all night too.
                        sunrise_client::platform::keep_working(
                            SWEEP_REASON,
                            "Fernsicht wird vorgerendert",
                            true,
                        );
                        r.title = format!("Fernsicht vorrendern ({dimension})");
                        r.phase = Phase::Running;
                    } else if now.duration_since(since) >= SETTLE * 10 {
                        end = Some("Fernsicht ist aus (LOD-Distanz 0?)");
                    }
                } else if now.duration_since(since) >= SETTLE {
                    let command = r.steps[r.step].command.clone();
                    log::info!("Handy: Vorrendern: {command}");
                    match self.handy_console(&command) {
                        Some(answer) => {
                            r.pending = Some((Asked::Start, answer));
                            r.last_ask = now;
                            r.phase = Phase::Running;
                        }
                        None => end = Some("Server antwortet nicht"),
                    }
                }
            }
            Phase::Running => {
                if !in_world {
                    end = Some("abgebrochen");
                } else if r.far_only {
                    match sunrise_sim::save::handy_lod::sweep_progress() {
                        Some(p) if p.finished => {
                            sunrise_sim::save::handy_lod::sweep_clear();
                            sunrise_client::platform::keep_working(SWEEP_REASON, "", false);
                            r.phase = Phase::Done(now);
                            r.title = if p.out_of_space {
                                "Gestoppt: Speicher fast voll".into()
                            } else {
                                "Vorrendern fertig".into()
                            };
                            r.detail = format!(
                                "in {} Min., Fernsicht wird gespeichert",
                                minutes(now.duration_since(r.began))
                            );
                            r.fraction = 1.0;
                        }
                        Some(p) if p.total == 0 => {
                            // Endless: how far out, how much is new, and the storage left.
                            r.detail = format!(
                                "Radius {} Blöcke, {} neue Chunks, {:.0}/s, frei {}",
                                grouped(p.radius as usize),
                                grouped(p.new),
                                p.per_second,
                                gigabytes(p.free_bytes)
                            );
                            r.fraction = (p.radius as f32 / FULL_REACH).min(1.0);
                        }
                        Some(p) => {
                            let left = p.total.saturating_sub(p.done) as f32
                                / p.per_second.max(0.1);
                            r.detail = format!(
                                "{} von {} Chunks, {:.0} Chunks/s, {} übrig",
                                grouped(p.done),
                                grouped(p.total),
                                p.per_second,
                                minutes(Duration::from_secs_f32(left.min(1e6)))
                            );
                            r.fraction = p.done as f32 / p.total.max(1) as f32;
                        }
                        None => end = Some("Fernsicht-Lauf fehlt"),
                    }
                } else if let Some((asked, answer)) = r.pending.take() {
                    match answer.try_recv() {
                        Ok((lines, _)) => {
                            let first = lines.first().cloned().unwrap_or_default();
                            if asked == Asked::Start {
                                log::info!("Handy: Vorrendern: {lines:?}");
                                if lines.iter().any(|l| l.contains("nknown")) {
                                    end = Some("/pregen fehlt");
                                }
                            } else if let Some((detail, fraction)) = progress(&first) {
                                r.detail = detail;
                                r.fraction = fraction;
                            } else if first.contains("No pregeneration") {
                                log::info!("Handy: Vorrendern: {} fertig", r.steps[r.step].name);
                                r.step += 1;
                                r.fraction = 0.0;
                                if r.step < r.steps.len() {
                                    r.phase = Phase::Settling(now);
                                    r.title = r.heading();
                                    r.detail = "Startet …".into();
                                } else {
                                    r.phase = Phase::Done(now);
                                    r.step = r.steps.len() - 1;
                                    r.title = "Vorrendern fertig".into();
                                    r.detail = format!(
                                        "in {} Min., Welt wird gespeichert",
                                        minutes(now.duration_since(r.began))
                                    );
                                    r.fraction = 1.0;
                                }
                            }
                        }
                        Err(TryRecvError::Empty) => r.pending = Some((asked, answer)),
                        Err(TryRecvError::Disconnected) => {}
                    }
                } else if now.duration_since(r.last_ask) >= ASK_EVERY {
                    r.pending = self
                        .handy_console("pregen status")
                        .map(|answer| (Asked::Status, answer));
                    r.last_ask = now;
                }
            }
            Phase::Done(since) => {
                // The far terrain's pages of what was generated are built meanwhile; Back closes
                // the world without waiting (the rest is built the next time it is played).
                let hurry = self.client.screen == Screen::Paused || self.pause;
                let waited = *r.building.get_or_insert(now);
                let building = sunrise_sim::save::handy_lod::progress()
                    .filter(|_| !hurry && now.duration_since(waited) < BUILD_LIMIT);
                if !in_world {
                    r.phase = Phase::Closing;
                } else if let Some((done, total)) = building {
                    r.phase = Phase::Done(now);
                    r.title = "Fernsicht wird gebaut".into();
                    r.detail = format!("Region {} von {total}", (done + 1).min(total));
                    r.fraction = done as f32 / total.max(1) as f32;
                } else if hurry || now.duration_since(since) >= DONE_SHOWN {
                    r.phase = Phase::Closing;
                    drop(guard);
                    if let Err(e) = self.close_world() {
                        log::warn!("Handy: Vorrendern: Welt schließen: {e}");
                    }
                    return;
                } else if r.title != "Vorrendern fertig" {
                    r.title = "Vorrendern fertig".into();
                    r.detail = "Fernsicht gebaut, Welt wird gespeichert".into();
                    r.fraction = 1.0;
                }
            }
            Phase::Closing => {
                if on_title {
                    let r = guard.take();
                    drop(guard);
                    if let Some(r) = r {
                        self.handy_prerender_finish(&r);
                    }
                    return;
                }
            }
        }
        if let Some(why) = end {
            let r = guard.take();
            drop(guard);
            if let Some(r) = r {
                log::warn!("Handy: Vorrendern beendet: {why}");
                sunrise_client::platform::keep_working(SWEEP_REASON, "", false);
                if r.far_only {
                    sunrise_sim::save::handy_lod::sweep_cancel();
                }
                self.common.options.pregen = r.pregen_before;
                // Out of the world it held, saved with what is done; the pause menu goes with it.
                if in_world {
                    if let Err(e) = self.close_world() {
                        log::warn!("Handy: Vorrendern: Welt schließen: {e}");
                    }
                }
            }
        }
    }

    /// Back on the title screen after a finished run: `--pregen` as it was, and LOD Distance up to
    /// the area that was generated (never down), saved with the graphics settings.
    fn handy_prerender_finish(&mut self, r: &Run) {
        self.common.options.pregen = r.pregen_before;
        // "Nur Fernsicht" leaves LOD Distance alone: the End's reach is the Handy page's.
        if r.far_only {
            log::info!(
                "Handy: Fernsicht-Lauf fertig in {}",
                minutes(Instant::now().duration_since(r.began))
            );
            return;
        }
        let want = (r.radius / 16).min(LOD_LIMIT);
        let settings = &mut self.client.settings.sunrise;
        if settings.lod_distance < want {
            settings.lod_distance = want;
            if let Some(dir) = sunrise_gameplay_common::game::options_path().parent() {
                settings.save(dir);
            }
            log::info!("Handy: Vorrendern: LOD Distance {want}");
        }
        log::info!(
            "Handy: Vorrendern fertig in {}",
            minutes(Instant::now().duration_since(r.began))
        );
    }
}
