//! Handy fork: "Vorrendern" in Select World. The list's Re-Create button becomes Vorrendern;
//! pressing it turns the bottom row into the radius choice, and a radius asks the game to open
//! the world and pregenerate it in the Overworld, the Nether and the End
//! (sunrise-client-gameplay's `game/handy/prerender.rs`), then come back here.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

/// The button in Re-Create's place (15), and the radius row's Cancel.
const PRERENDER: u8 = 180;
const CANCEL: u8 = 184;
/// The radius row: blocks around the spawn.
const RADII: [(u8, u32); 3] = [(181, 1000), (182, 2500), (183, 5000)];

/// The bottom row shows the radius choice. One title screen per process, so a flag will do.
static CHOOSING: AtomicBool = AtomicBool::new(false);

/// A button of this file.
pub(super) fn owns(id: u8) -> bool {
    (PRERENDER..=CANCEL).contains(&id)
}

fn relabel(b: &mut Button, id: u8, label: &str, enabled: bool) {
    b.id = id;
    b.label = label.to_owned();
    b.text = None;
    b.enabled = enabled;
}

/// Select World's buttons as the fork has them: Vorrendern for Re-Create, and while the radius
/// is chosen, the bottom row's radii and Cancel with the top row saying what they are for.
pub(super) fn select_buttons(buttons: &mut [Button], can_play: bool) {
    if !can_play {
        CHOOSING.store(false, Ordering::Relaxed);
    }
    let choosing = CHOOSING.load(Ordering::Relaxed);
    for b in buttons.iter_mut() {
        match (b.id, choosing) {
            (15, false) => relabel(b, PRERENDER, "Vorrendern", can_play),
            (10, true) => relabel(b, 10, "Vorrendern: Radius?", false),
            (11, true) => relabel(b, 11, "Oberwelt, Nether, End", false),
            (13, true) => relabel(b, RADII[0].0, "1000", true),
            (14, true) => relabel(b, RADII[1].0, "2500", true),
            (15, true) => relabel(b, RADII[2].0, "5000", true),
            (12, true) => relabel(b, CANCEL, "Abbrechen", true),
            _ => {}
        }
    }
}

/// A press on one of this file's buttons, with the selected world's folder.
pub(super) fn select_click(folder: Option<String>, id: u8) -> Action {
    match id {
        PRERENDER => {
            CHOOSING.store(folder.is_some(), Ordering::Relaxed);
            Action::None
        }
        CANCEL => {
            CHOOSING.store(false, Ordering::Relaxed);
            Action::None
        }
        _ => {
            CHOOSING.store(false, Ordering::Relaxed);
            let radius = RADII.iter().find(|(i, _)| *i == id).map(|&(_, r)| r);
            match (folder, radius) {
                (Some(folder), Some(radius)) => Action::Prerender { folder, radius },
                _ => Action::None,
            }
        }
    }
}
