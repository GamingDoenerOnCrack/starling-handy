//! Handy fork: "Vorrendern" in Select World. The list's Re-Create button becomes Vorrendern;
//! pressing it turns the bottom row into the radius choice, and a radius asks the game to open
//! the world and pregenerate it in the Overworld, the Nether and the End
//! (sunrise-client-gameplay's `game/handy/prerender.rs`), then come back here. The mode button
//! switches to "nur Fernsicht": far terrain's detail is generated for the dimension the world
//! was left in, and kept for far terrain alone, without saving chunks (much less storage, and
//! farther for the same time).
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

/// The button in Re-Create's place (15), and the radius row's Cancel.
const PRERENDER: u8 = 180;
const CANCEL: u8 = 184;
/// The mode switch: everything, or far terrain only.
const MODE: u8 = 185;
/// The radius row: blocks around the spawn (everything) or around 0, 0 (far terrain only).
/// Far terrain only: 0 is endless (until stopped).
const RADII: [(u8, u32, u32); 3] = [(181, 1000, 8000), (182, 2500, 32000), (183, 5000, 0)];

/// The bottom row shows the radius choice. One title screen per process, so a flag will do.
static CHOOSING: AtomicBool = AtomicBool::new(false);
/// "Nur Fernsicht" is chosen.
static FAR_ONLY: AtomicBool = AtomicBool::new(false);

/// A button of this file.
pub(super) fn owns(id: u8) -> bool {
    (PRERENDER..=MODE).contains(&id)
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
    let far_only = FAR_ONLY.load(Ordering::Relaxed);
    let radius = |i: usize| {
        let (_, all, far) = RADII[i];
        match (far_only, far) {
            (true, 0) => "Endlos".to_owned(),
            (true, far) => far.to_string(),
            (false, _) => all.to_string(),
        }
    };
    for b in buttons.iter_mut() {
        match (b.id, choosing) {
            (15, false) => relabel(b, PRERENDER, "Vorrendern", can_play),
            (10, true) => relabel(b, 10, "Vorrendern: Radius?", false),
            (11, true) => relabel(
                b,
                MODE,
                if far_only {
                    "Nur Fernsicht"
                } else {
                    "Oberwelt, Nether, End"
                },
                true,
            ),
            (13, true) => relabel(b, RADII[0].0, &radius(0), true),
            (14, true) => relabel(b, RADII[1].0, &radius(1), true),
            (15, true) => relabel(b, RADII[2].0, &radius(2), true),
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
        MODE => {
            FAR_ONLY.fetch_xor(true, Ordering::Relaxed);
            Action::None
        }
        _ => {
            CHOOSING.store(false, Ordering::Relaxed);
            let far_only = FAR_ONLY.load(Ordering::Relaxed);
            let radius = RADII
                .iter()
                .find(|(i, ..)| *i == id)
                .map(|&(_, all, far)| if far_only { far } else { all });
            match (folder, radius) {
                (Some(folder), Some(radius)) => Action::Prerender {
                    folder,
                    radius,
                    far_only,
                },
                _ => Action::None,
            }
        }
    }
}
