//! Handy fork: the Handy page in Sunrise Settings (a row on its Extras page opens it), and its
//! settings in `sunrise-handy.txt`. Both go through Sunrise's platform registries
//! (`sunrise_hooks::pages`, `sunrise_hooks::settings`, `sunrise_hooks::lang`), so no engine screen
//! names them; the values are `sunrise_level::handy`'s atomics, which far terrain and the game
//! read. Starling's Android entry (`android_lib.rs` `register_parts`) calls [`register`].
use std::sync::atomic::{AtomicBool, AtomicU8};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use sunrise_hooks::pages::{Act, Label, Page, Place, Row};
use sunrise_hooks::settings::Store;
use sunrise_level::handy as h;

/// The page's text, German and English.
pub static LANG: &sunrise_hooks::lang::Files = &[("en_us", EN_US), ("de_de", DE_DE)];

/// Registers the page, its settings and its text. Before the game starts.
pub fn register() -> [Result<(), sunrise_hooks::TooLate>; 3] {
    [
        sunrise_hooks::lang::register(LANG),
        sunrise_hooks::settings::register(&SETTINGS),
        sunrise_hooks::pages::register(&PAGE),
    ]
}

/// One row of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    HeadEnd,
    EndReach,
    EndReachRound,
    EndQuality,
    EndSeedDetail,
    EndIslandsFine,
    HeadView,
    Focus,
    Lookout,
    ZoomBoost,
    Haze,
    HeadFar,
    FarSaved,
    GentleRefresh,
    DecorationBoost,
    HoldFps,
    Battery,
    HeadStatus,
    Status,
    Store,
    Delete,
}

const ITEMS: [Item; 21] = [
    Item::HeadEnd,
    Item::EndReach,
    Item::EndReachRound,
    Item::EndQuality,
    Item::EndSeedDetail,
    Item::EndIslandsFine,
    Item::HeadView,
    Item::Focus,
    Item::Lookout,
    Item::ZoomBoost,
    Item::Haze,
    Item::HeadFar,
    Item::FarSaved,
    Item::GentleRefresh,
    Item::DecorationBoost,
    Item::HoldFps,
    Item::Battery,
    Item::HeadStatus,
    Item::Status,
    Item::Store,
    Item::Delete,
];

/// A switch of the page: its key in `sunrise-handy.txt`, its label, its atomic and default.
struct Switch {
    item: Item,
    key: &'static str,
    label: &'static str,
    flag: &'static AtomicBool,
    default: bool,
}

static SWITCHES: [Switch; 10] = [
    Switch {
        item: Item::HoldFps,
        key: "holdFps",
        label: "handy.hold_fps",
        flag: &h::HOLD_FPS,
        default: false,
    },
    Switch {
        item: Item::EndSeedDetail,
        key: "endSeedDetail",
        label: "handy.end_seed_detail",
        flag: &h::END_SEED_DETAIL,
        default: false,
    },
    Switch {
        item: Item::EndIslandsFine,
        key: "endIslandsFine",
        label: "handy.end_islands_fine",
        flag: &h::END_ISLANDS_FINE,
        default: true,
    },
    Switch {
        item: Item::Focus,
        key: "focus",
        label: "handy.focus",
        flag: &h::FOCUS,
        default: false,
    },
    Switch {
        item: Item::Lookout,
        key: "lookout",
        label: "handy.lookout",
        flag: &h::LOOKOUT,
        default: false,
    },
    Switch {
        item: Item::Haze,
        key: "haze",
        label: "handy.haze",
        flag: &h::HAZE,
        default: false,
    },
    Switch {
        item: Item::FarSaved,
        key: "farSaved",
        label: "handy.far_saved",
        flag: &h::FAR_SAVED,
        default: true,
    },
    Switch {
        item: Item::GentleRefresh,
        key: "gentleRefresh",
        label: "handy.gentle_refresh",
        flag: &h::GENTLE_REFRESH,
        default: true,
    },
    Switch {
        item: Item::DecorationBoost,
        key: "decorationBoost",
        label: "handy.decoration_boost",
        flag: &h::DECORATION_BOOST,
        default: false,
    },
    Switch {
        item: Item::Battery,
        key: "battery",
        label: "handy.battery",
        flag: &h::BATTERY,
        default: false,
    },
];

fn switch(item: Item) -> Option<&'static Switch> {
    SWITCHES.iter().find(|s| s.item == item)
}

/// A setting stepped through a few values: its key, its values as written and their labels.
struct Choice {
    item: Item,
    key: &'static str,
    label: &'static str,
    value: &'static AtomicU8,
    /// (stored number, as written in the file, label key)
    steps: &'static [(u8, &'static str, &'static str)],
    default: u8,
}

static CHOICES: [Choice; 2] = [
    Choice {
        item: Item::EndQuality,
        key: "endQuality",
        label: "handy.end_quality",
        value: &h::END_QUALITY,
        steps: &[
            (0, "normal", "handy.value.normal"),
            (1, "high", "handy.value.high"),
            (2, "ultra", "handy.value.ultra"),
            (4, "extreme", "handy.value.extreme"),
            (5, "maximum", "handy.value.maximum"),
            (3, "auto", "handy.value.auto"),
        ],
        default: 0,
    },
    Choice {
        item: Item::ZoomBoost,
        key: "zoomBoost",
        label: "handy.zoom_boost",
        value: &h::ZOOM_BOOST,
        steps: &[
            (3, "3", "handy.value.normal"),
            (8, "8", "handy.value.high"),
            (24, "24", "handy.value.ultra"),
            (64, "64", "handy.value.extreme"),
        ],
        default: 3,
    },
];

fn choice(item: Item) -> Option<&'static Choice> {
    CHOICES.iter().find(|c| c.item == item)
}

impl Choice {
    fn index(&self) -> usize {
        let now = self.value.load(std::sync::atomic::Ordering::Relaxed);
        self.steps.iter().position(|s| s.0 == now).unwrap_or(0)
    }
    fn step(&self, back: bool) {
        let n = self.steps.len();
        let next = if back {
            (self.index() + n - 1) % n
        } else {
            (self.index() + 1) % n
        };
        h::put(self.value, self.steps[next].0);
    }
}

/// When Delete was pressed the first time: a second press within a few seconds deletes.
static DELETE_ASKED: Mutex<Option<Instant>> = Mutex::new(None);
const DELETE_CONFIRM: Duration = Duration::from_secs(5);

fn delete_asked() -> bool {
    DELETE_ASKED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|t| t.elapsed() < DELETE_CONFIRM)
}

/// The settings in `sunrise-handy.txt`.
pub static SETTINGS: Settings = Settings;
pub struct Settings;

impl Store for Settings {
    fn file(&self) -> &'static str {
        "sunrise-handy.txt"
    }
    fn owns(&self, key: &str) -> bool {
        // `endReach` (multiples) gave way to `endReachChunks`: an old line is read and dropped.
        SWITCHES.iter().any(|s| s.key == key)
            || CHOICES.iter().any(|c| c.key == key)
            || key == REACH_KEY
            || key == "endReach"
    }
    fn load(&self, key: &str, value: &str) {
        if key == REACH_KEY {
            if let Ok(chunks) = value.trim().parse::<u32>() {
                set_reach(chunks);
            }
        } else if let Some(s) = SWITCHES.iter().find(|s| s.key == key) {
            match value {
                "true" => h::set(s.flag, true),
                "false" => h::set(s.flag, false),
                _ => {}
            }
        } else if let Some(c) = CHOICES.iter().find(|c| c.key == key)
            && let Some(step) = c.steps.iter().find(|s| s.1 == value)
        {
            h::put(c.value, step.0);
        }
    }
    fn save(&self, line: &mut dyn FnMut(&str, &str)) {
        for s in &SWITCHES {
            line(s.key, if h::on(s.flag) { "true" } else { "false" });
        }
        for c in &CHOICES {
            line(c.key, c.steps[c.index()].1);
        }
        line(REACH_KEY, &reach().to_string());
    }
    fn is_default(&self) -> bool {
        SWITCHES.iter().all(|s| h::on(s.flag) == s.default)
            && CHOICES.iter().all(|c| h::get(c.value) == c.default)
            && reach() == REACH_DEFAULT
    }
}

/// End Reach in `sunrise-handy.txt`, and its default (32,768 blocks).
const REACH_KEY: &str = "endReachChunks";
const REACH_DEFAULT: u32 = 2048;

fn reach() -> u32 {
    h::END_REACH_CHUNKS.load(std::sync::atomic::Ordering::Relaxed)
}
fn set_reach(chunks: u32) {
    let max = sunrise_level::lod_data::MAX_CHUNKS;
    h::END_REACH_CHUNKS.store(
        chunks.clamp(h::END_REACH_MIN, max),
        std::sync::atomic::Ordering::Relaxed,
    );
}
/// The slider runs on a log scale from `END_REACH_MIN` to `MAX_CHUNKS`: every number between.
fn reach_position() -> f32 {
    let span = (sunrise_level::lod_data::MAX_CHUNKS as f32 / h::END_REACH_MIN as f32).ln();
    ((reach() as f32 / h::END_REACH_MIN as f32).ln() / span).clamp(0.0, 1.0)
}
fn reach_from(position: f32) -> u32 {
    let span = sunrise_level::lod_data::MAX_CHUNKS as f32 / h::END_REACH_MIN as f32;
    (h::END_REACH_MIN as f32 * span.powf(position.clamp(0.0, 1.0))).round() as u32
}
/// `n` to two significant figures: 1337 becomes 1300, 8192 becomes 8200 (then the most).
fn rounded(n: u32) -> u32 {
    let mut step = 1;
    while n / step >= 100 {
        step *= 10;
    }
    ((n + step / 2) / step) * step
}
/// `n` with dots between thousands: 13.176.794.
fn grouped(n: u64) -> String {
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
/// About how many chunks End Reach shows (a circle of that radius), in words: 13,2 Millionen.
fn chunks_in_reach(radius: u32) -> String {
    let n = std::f64::consts::PI * f64::from(radius) * f64::from(radius);
    if n >= 1e9 {
        format!("{:.1} Milliarden", n / 1e9).replace('.', ",")
    } else if n >= 1e6 {
        format!("{:.1} Millionen", n / 1e6).replace('.', ",")
    } else if n >= 1e3 {
        format!("{:.0} Tausend", n / 1e3)
    } else {
        format!("{n:.0}")
    }
}

/// The Handy page.
pub static PAGE: HandyPage = HandyPage;
pub struct HandyPage;

fn megabytes(bytes: u64) -> String {
    if bytes == u64::MAX {
        "?".to_owned()
    } else {
        format!("{:.1} MB", bytes as f64 / 1_000_000.0)
    }
}

impl Page for HandyPage {
    fn id(&self) -> &'static str {
        "handy.page"
    }
    fn title(&self) -> &'static str {
        "handy.page.title"
    }
    fn place(&self) -> Place {
        Place::SunriseSettings
    }
    fn rows(&self, rows: &mut Vec<Row>) {
        for item in ITEMS {
            let row = match item {
                Item::HeadEnd => Row::Heading("handy.head.end"),
                Item::HeadView => Row::Heading("handy.head.view"),
                Item::HeadFar => Row::Heading("handy.head.far"),
                Item::HeadStatus => Row::Heading("handy.head.status"),
                Item::Status => {
                    let gpu = h::GPU_CENTI_MS.load(std::sync::atomic::Ordering::Relaxed);
                    let auto = if h::get(&h::END_QUALITY) == 3 {
                        format!(" · Auto {}/{}", h::get(&h::AUTO_STEP), h::AUTO_MAX)
                    } else {
                        String::new()
                    };
                    Row::Note(format!("GPU {:.1} ms{auto}", f64::from(gpu) / 100.0))
                }
                Item::Store => Row::Note(format!(
                    "Far store / Fernsicht-Speicher: {}",
                    megabytes(h::FAR_STORE_BYTES.load(std::sync::atomic::Ordering::Relaxed))
                )),
                Item::EndReach => Row::Slider {
                    label: "handy.end_reach",
                    value: reach_position(),
                    text: Label::Value(format!(
                        "{} Chunks ({} Blöcke)",
                        grouped(u64::from(reach())),
                        grouped(u64::from(reach()) * 16)
                    )),
                },
                Item::EndReachRound => Row::button("handy.end_reach.round"),
                Item::Delete => Row::button(if delete_asked() {
                    "handy.far_store.confirm"
                } else {
                    "handy.far_store.delete"
                }),
                other => {
                    if let Some(s) = switch(other) {
                        Row::toggle(s.label, h::on(s.flag))
                    } else if let Some(c) = choice(other) {
                        Row::Cycle {
                            label: c.label,
                            value: Label::Key(c.steps[c.index()].2),
                        }
                    } else {
                        Row::Heading("handy.page.title")
                    }
                }
            };
            rows.push(row);
        }
    }
    fn act(&self, row: usize, act: Act) {
        let Some(&item) = ITEMS.get(row) else {
            return;
        };
        if item == Item::EndReach {
            if let Act::Slide(position) = act {
                set_reach(reach_from(position));
            }
            return;
        }
        if item == Item::EndReachRound {
            if matches!(act, Act::Press | Act::PressBack) {
                set_reach(rounded(reach()));
            }
            return;
        }
        let back = matches!(act, Act::PressBack);
        if !matches!(act, Act::Press | Act::PressBack) {
            return;
        }
        if item == Item::Delete {
            let mut asked = DELETE_ASKED.lock().unwrap_or_else(|e| e.into_inner());
            if asked.is_some_and(|t| t.elapsed() < DELETE_CONFIRM) {
                *asked = None;
                h::set(&h::FAR_STORE_DELETE, true);
            } else {
                *asked = Some(Instant::now());
            }
        } else if let Some(s) = switch(item) {
            h::set(s.flag, !h::on(s.flag));
        } else if let Some(c) = choice(item) {
            c.step(back);
        }
    }
    fn tooltip(&self, row: usize) -> Option<Label> {
        let key = match ITEMS.get(row)? {
            Item::EndReach | Item::EndReachRound => {
                return Some(Label::Value(format!(
                    "Bis {} Blöcke um die Hauptinsel: etwa {} Chunks. Weniger = schneller, mehr = weiter.",
                    grouped(u64::from(reach()) * 16),
                    chunks_in_reach(reach())
                )));
            }
            Item::EndQuality => "handy.end_quality.about",
            Item::EndSeedDetail => "handy.end_seed_detail.about",
            Item::EndIslandsFine => "handy.end_islands_fine.about",
            Item::Focus => "handy.focus.about",
            Item::Lookout => "handy.lookout.about",
            Item::ZoomBoost => "handy.zoom_boost.about",
            Item::Haze => "handy.haze.about",
            Item::FarSaved => "handy.far_saved.about",
            Item::GentleRefresh => "handy.gentle_refresh.about",
            Item::DecorationBoost => "handy.decoration_boost.about",
            Item::HoldFps => "handy.hold_fps.about",
            Item::Battery => "handy.battery.about",
            Item::Store | Item::Delete => "handy.far_store.about",
            _ => return None,
        };
        Some(Label::Key(key))
    }
}

const DE_DE: &str = r#"{
  "handy.page.title": "Handy",
  "handy.head.end": "End",
  "handy.head.view": "Sicht",
  "handy.head.far": "Fernsicht und Leistung",
  "handy.head.status": "Stand",
  "handy.end_reach": "End-Reichweite",
  "handy.end_reach.about": "Wie weit man im End sieht, in Chunks. Bis 131.072 Blöcke in jede Richtung.",
  "handy.end_reach.round": "End-Reichweite runden",
  "handy.end_quality": "End-Qualität",
  "handy.end_quality.about": "Wie fein die Fernsicht im End ist. Extrem: viel feiner und mit allen Details aus dem Seed. Maximum: alles bis 80 Chunks (bzw. die End-Reichweite) in voller Auflösung, jeder Block, dahinter wie Extrem. Für überall perfekt die End-Reichweite auf höchstens 80 stellen. Auto hält die Grafikkarte bei etwa 12 ms und dreht runter, wenn das Handy warm wird.",
  "handy.end_seed_detail": "End-Details aus dem Seed",
  "handy.end_seed_detail.about": "Ferne End-Chunks werden mit Chorus, kleinen Inseln und Endstädten erzeugt und für später gemerkt. Kostet CPU.",
  "handy.end_islands_fine": "Kleine Inseln halten",
  "handy.end_islands_fine.about": "Ferne End-Felder prüfen vier Punkte statt einem: kleine Inseln verschwinden und flackern nicht.",
  "handy.focus": "Schärfer in Blickrichtung",
  "handy.focus.about": "Die Fernsicht wird dort eine Stufe feiner, wo du hinschaust. Hinter dir bleibt sie wie bisher.",
  "handy.lookout": "Aussichts-Modus",
  "handy.lookout.about": "Wer kurz still steht oder zoomt, bekommt eine feinere Fernsicht. Beim Loslaufen wieder normal.",
  "handy.zoom_boost": "Zoom-Schärfe",
  "handy.zoom_boost.about": "Wie viel feiner der Zoom die Fernsicht macht (Zoom bis 64x). Höher kostet mehr, solange gezoomt wird.",
  "handy.haze": "Dunst in der Ferne",
  "handy.haze.about": "Ein leichter Dunst nur ganz weit weg, wenn der Nebel aus ist: mehr Tiefe, kein harter Rand.",
  "handy.far_saved": "Fernsicht aus gespeicherten Chunks",
  "handy.far_saved.about": "Die Fernsicht zeigt gespeicherte Chunks bis zum Horizont, wie Voxy.",
  "handy.gentle_refresh": "Sanftes Nachladen",
  "handy.gentle_refresh.about": "Neue Fernsicht-Seiten kommen nach und nach statt alle auf einmal. Weniger Ruckler.",
  "handy.decoration_boost": "Mehr Kerne für die Fernsicht",
  "handy.decoration_boost.about": "Die Fernsicht lädt mit mehr Kernen (ab der nächsten Welt), und im Stand erzeugen mehr Kerne ihre Details. Schneller, wird wärmer.",
  "handy.battery": "Akku-Modus",
  "handy.battery.about": "Höchstens 40 Bilder pro Sekunde und eine etwas gröbere Fernsicht. Für lange Runden ohne Kabel.",
  "handy.far_store.delete": "Fernsicht-Speicher löschen",
  "handy.far_store.confirm": "Wirklich löschen? Nochmal tippen",
  "handy.far_store.about": "Die Fernsicht-Seiten der aktuellen Welt und Dimension. Löschen baut sie beim Spielen neu auf, die Welt selbst bleibt.",
  "handy.value.x4": "×4",
  "handy.value.x8": "×8",
  "handy.value.whole_end": "Ganzes End",
  "handy.value.normal": "Normal",
  "handy.value.high": "Hoch",
  "handy.value.ultra": "Ultra",
  "handy.value.extreme": "Extrem",
  "handy.value.maximum": "Maximum",
  "handy.hold_fps": "60 fps halten",
  "handy.hold_fps.about": "Plant die Fernsicht zu viele Kacheln, wird sie etwas gröber, bis die 60 fps wieder halten. Aus: immer die eingestellte Qualität.",
  "handy.value.auto": "Auto"
}"#;

const EN_US: &str = r#"{
  "handy.page.title": "Handy",
  "handy.head.end": "The End",
  "handy.head.view": "View",
  "handy.head.far": "Far terrain and performance",
  "handy.head.status": "Status",
  "handy.end_reach": "End Reach",
  "handy.end_reach.about": "How far you see in the End, in chunks. Up to 131,072 blocks each way.",
  "handy.end_reach.round": "Round End Reach",
  "handy.end_quality": "End Quality",
  "handy.end_quality.about": "How fine far terrain is in the End. Extreme: much finer, with every detail from the seed. Maximum: everything out to 80 chunks (or the End Reach) at full resolution, every block, Extreme beyond. For perfect everywhere set End Reach to 80 or less. Auto keeps the GPU near 12 ms and steps down when the phone gets warm.",
  "handy.end_seed_detail": "End Detail from the Seed",
  "handy.end_seed_detail.about": "Far End chunks are generated with chorus, small islands and End cities, and kept for later. Costs CPU.",
  "handy.end_islands_fine": "Keep Small Islands",
  "handy.end_islands_fine.about": "Far End cells test four points instead of one: small islands no longer vanish or flicker.",
  "handy.focus": "Sharper Where You Look",
  "handy.focus.about": "Far terrain is a step finer where you look. Behind you it stays as before.",
  "handy.lookout": "Lookout Mode",
  "handy.lookout.about": "Standing still for a moment or zooming makes far terrain finer, until you move again.",
  "handy.zoom_boost": "Zoom Sharpness",
  "handy.zoom_boost.about": "How much finer a zoom makes far terrain (zoom up to 64x). Higher costs more while zoomed.",
  "handy.haze": "Distant Haze",
  "handy.haze.about": "A light haze far away while fog is off: more depth, no hard edge.",
  "handy.far_saved": "Far Terrain from Saved Chunks",
  "handy.far_saved.about": "Far terrain shows saved chunks out to the horizon, like Voxy.",
  "handy.gentle_refresh": "Gentle Refresh",
  "handy.gentle_refresh.about": "New far terrain pages arrive a few at a time instead of all at once. Fewer stutters.",
  "handy.decoration_boost": "More Cores for Far Terrain",
  "handy.decoration_boost.about": "Far terrain loads with more cores (from the next world on), and more cores build its detail while you stand still. Faster, runs warmer.",
  "handy.battery": "Battery Mode",
  "handy.battery.about": "At most 40 frames a second and slightly coarser far terrain, for long sessions unplugged.",
  "handy.far_store.delete": "Delete Far Terrain Store",
  "handy.far_store.confirm": "Really delete? Tap again",
  "handy.far_store.about": "This world's and dimension's far terrain pages. Deleting rebuilds them as you play; the world itself stays.",
  "handy.value.x4": "×4",
  "handy.value.x8": "×8",
  "handy.value.whole_end": "Whole End",
  "handy.value.normal": "Normal",
  "handy.value.high": "High",
  "handy.value.ultra": "Ultra",
  "handy.value.extreme": "Extreme",
  "handy.value.maximum": "Maximum",
  "handy.hold_fps": "Hold 60 fps",
  "handy.hold_fps.about": "When far terrain plans too many tiles, it gets a little coarser until 60 fps hold again. Off: always the chosen quality.",
  "handy.value.auto": "Auto"
}"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_has_text_and_the_settings_read_back() {
        for (_, json) in LANG {
            assert!(json.trim_start().starts_with('{') && json.contains("\"handy.page.title\""));
        }
        let mut rows = Vec::new();
        PAGE.rows(&mut rows);
        assert_eq!(rows.len(), ITEMS.len());
        assert!(SETTINGS.is_default());
        SETTINGS.load("endReachChunks", "1337");
        assert_eq!(reach(), 1337);
        assert_eq!(rounded(1337), 1300);
        SETTINGS.load("endReachChunks", "2048");
        assert!(SETTINGS.is_default());
        assert_eq!(reach_from(reach_position()), 2048);
    }
}
