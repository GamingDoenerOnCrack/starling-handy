//! Handy fork: Vorrendern. Select World's Vorrendern button (sunrise-client's `title/handy.rs`)
//! asks for a world and a radius; the world opens, Sunrise's `/pregen` runs as its console in the
//! Overworld, the Nether and the End one after the other, a line over the hotbar says how far it
//! is, and the world saves and closes once all three are done. Far terrain (LOD Distance) is
//! raised to the area afterwards, so what was generated also shows from afar.
//!
//! The run is process-wide state of its own (one game per process), so the game's structs stay as
//! Sunrise has them and a sync meets only the few lines that call in here.
use sunrise_client::text::Text;
use sunrise_gameplay_common::game::owner_link::{ControlRequest, OwnerRequest};
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Once in the world, this long before the first task starts (spawn chunks and light settle).
const SETTLE: Duration = Duration::from_secs(3);
/// How often the progress is asked for.
const ASK_EVERY: Duration = Duration::from_secs(1);
/// How long the world may take to open.
const OPEN_LIMIT: Duration = Duration::from_secs(180);
/// The finished line shows this long before the world closes.
const DONE_SHOWN: Duration = Duration::from_secs(4);
/// The farthest LOD Distance the run sets on its own (chunks): beyond it a phone's GPU suffers.
const LOD_LIMIT: u32 = 128;

type Answer = (Vec<String>, Option<(bool, i32)>);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// The world is opening.
    Opening,
    /// In the world since then: the next dimension's task starts after `SETTLE`.
    Settling(Instant),
    /// A task runs and its progress is asked for.
    Running,
    /// All done: the line says so, then the world closes.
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
    steps: Vec<Step>,
    step: usize,
    phase: Phase,
    began: Instant,
    /// `--pregen` as it was: the run turns the command on for its world.
    pregen_before: bool,
    pending: Option<(Asked, Receiver<Answer>)>,
    last_ask: Instant,
    last_line: Instant,
    line: String,
}

static RUN: Mutex<Option<Run>> = Mutex::new(None);

fn run() -> MutexGuard<'static, Option<Run>> {
    RUN.lock().unwrap_or_else(|e| e.into_inner())
}

/// The three tasks: the Overworld around its spawn, the Nether an eighth as far (a Nether block
/// is eight of the Overworld's, so the same ground through portals), the End around its island.
fn steps(radius: u32) -> Vec<Step> {
    let nether = (radius / 8).max(256);
    let end = radius.min(2500);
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

/// "Pregenerating minecraft:overworld: 6093 of 12061 chunks (50.5%), 201.7 chunks/s, 30s left"
/// as the line over the hotbar says it.
fn progress(status: &str) -> Option<String> {
    let rest = status.strip_prefix("Pregenerating ")?;
    let (_, numbers) = rest.split_once(": ")?;
    Some(
        numbers
            .replace(" of ", " von ")
            .replace(" chunks/s", " Chunks/s")
            .replace(" chunks", " Chunks")
            .replace(" left", " übrig"),
    )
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
    ) -> sunrise_client::Result<()> {
        if run().is_some() {
            log::warn!("Handy: Vorrendern läuft schon");
            return Ok(());
        }
        log::info!("Handy: Vorrendern {folder}, Radius {radius}");
        let pregen_before = self.common.options.pregen;
        // The world's server offers /pregen from its start (`sync_pregen_option`).
        self.common.options.pregen = true;
        let now = Instant::now();
        *run() = Some(Run {
            radius,
            steps: steps(radius),
            step: 0,
            phase: Phase::Opening,
            began: now,
            pregen_before,
            pending: None,
            last_ask: now,
            last_line: now,
            line: "Vorrendern: Welt wird geöffnet …".into(),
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

    /// Each frame: the run's next move, and its line over the hotbar once a second.
    pub(in crate::game) fn handy_prerender_frame(&mut self) {
        let mut guard = run();
        let Some(r) = guard.as_mut() else {
            return;
        };
        let now = Instant::now();
        let on_title = self.client.title.0.is_some();
        let in_world = self.player.is_some() && !on_title && self.client.integrated.is_some();
        // The tasks report to the chat (their start, every few seconds, each status asked for);
        // the line over the hotbar says it all, so the chat is cleared of them.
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
        let mut end: Option<&'static str> = None;
        match r.phase {
            Phase::Opening => {
                if in_world {
                    r.phase = Phase::Settling(now);
                } else if now.duration_since(r.began) > OPEN_LIMIT {
                    end = Some("Welt ließ sich nicht öffnen");
                }
            }
            Phase::Settling(since) => {
                if !in_world {
                    end = Some("abgebrochen");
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
                } else if let Some((asked, answer)) = r.pending.take() {
                    match answer.try_recv() {
                        Ok((lines, _)) => {
                            let first = lines.first().cloned().unwrap_or_default();
                            if asked == Asked::Start {
                                log::info!("Handy: Vorrendern: {lines:?}");
                                if lines.iter().any(|l| l.contains("nknown")) {
                                    end = Some("/pregen fehlt");
                                }
                            } else if let Some(p) = progress(&first) {
                                r.line = format!(
                                    "Vorrendern {} ({}/{}): {p}",
                                    r.steps[r.step].name,
                                    r.step + 1,
                                    r.steps.len()
                                );
                            } else if first.contains("No pregeneration") {
                                log::info!("Handy: Vorrendern: {} fertig", r.steps[r.step].name);
                                r.step += 1;
                                if r.step < r.steps.len() {
                                    r.phase = Phase::Settling(now);
                                    r.line = format!("Vorrendern: {} …", r.steps[r.step].name);
                                } else {
                                    r.phase = Phase::Done(now);
                                    r.line = format!(
                                        "Vorrendern fertig ({} Min.), Welt wird gespeichert",
                                        minutes(now.duration_since(r.began))
                                    );
                                    r.last_line = now - ASK_EVERY;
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
                if !in_world {
                    r.phase = Phase::Closing;
                } else if now.duration_since(since) >= DONE_SHOWN {
                    r.phase = Phase::Closing;
                    drop(guard);
                    if let Err(e) = self.close_world() {
                        log::warn!("Handy: Vorrendern: Welt schließen: {e}");
                    }
                    return;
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
                self.common.options.pregen = r.pregen_before;
                if !on_title {
                    self.client
                        .titles
                        .set_overlay(Text::literal(format!("Vorrendern: {why}")), false);
                }
            }
            return;
        }
        if in_world && now.duration_since(r.last_line) >= ASK_EVERY {
            r.last_line = now;
            let line = r.line.clone();
            drop(guard);
            self.client.titles.set_overlay(Text::literal(line), false);
        }
    }

    /// Back on the title screen after a finished run: `--pregen` as it was, and LOD Distance up to
    /// the area that was generated (never down), saved with the graphics settings.
    fn handy_prerender_finish(&mut self, r: &Run) {
        self.common.options.pregen = r.pregen_before;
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
