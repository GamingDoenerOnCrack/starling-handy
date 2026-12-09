//! Handy fork: far terrain from the world's own saved chunks at every distance, the way Voxy draws
//! it. Upstream reads saved chunks only into far cells up to a chunk wide (four blocks with Reduced
//! or Mobile far detail); every coarser cell is the generator's noise: bare ground without trees,
//! snow cover, structures or builds, and End islands without chorus. A pregenerated world
//! (Vorrendern) has all of that saved, so here it reaches the horizon.
//!
//! Like Voxy's, the data is a pyramid kept on disk beside the save
//! (`<dimension>/data/handy_lod`), so far tiles read a few small pages instead of decoding
//! thousands of chunks:
//! - level 0: one column per saved chunk, the chunk's own footprint reduced (`Column::reduced`,
//!   as upstream reduces a chunk-wide cell), one page per region file;
//! - level k: cells of 2^k chunks, each the upper median of its four children by height: a
//!   cell keeps what at least half of it holds (a forest's canopy, a mountain, an island), and a
//!   lone tree or spike doesn't raise a whole kilometre-wide cell. 32x32 cells a page. In the
//!   End, whose islands float in the void, cells up to 64 blocks hold every island under them
//!   (`Column::reduced` again), or the small ones vanish a few hundred blocks out.
//!
//! A background thread builds the pages behind the save: a region's once it has stopped changing
//! for a while (pregeneration's band or the autosave moved on), then the levels above it. Far tiles
//! over new pages are sampled again (`take_changed`, read by the client's world update), a few at
//! a time (the Handy page's Gentle Refresh), so a burst of new pages doesn't stall a frame.
//!
//! Chunks the generator decorated for far terrain alone (never saved) count too: each one's
//! column goes into a seed page of its region (`seed`), and a region's level-0 page takes the
//! seed's cells where no chunk is saved. So detail generated once (the End's chorus and islands
//! far out, `handy::END_SEED_DETAIL`) shows from every distance afterwards, and a sweep
//! (Vorrendern's "nur Fernsicht", `sweep_start`) fills the pages without saving a chunk.
//!
//! The End's far cells wider than `handy::END_FINE_FROM` are the union of four samples
//! (`end_union`), or small islands far out drop out of single samples and flicker.
use super::*;
use std::{
    collections::VecDeque,
    io::Write as _,
    sync::{
        LazyLock, Weak,
        atomic::{AtomicI32, Ordering as AtomicOrdering},
    },
    time::{Duration, Instant, SystemTime},
};
use sunrise_level::handy as h;
use sunrise_level::lod_data::{Column, Span, Spans};

/// Cells a page side: a level-0 page is one region file.
const PAGE: i32 = 32;
const CELLS: usize = (PAGE * PAGE) as usize;
/// Levels 0..LEVELS: cells of one chunk up to 512 (8,192 blocks, the coarsest far cells since
/// the fork's level 13, `lod_data::MAX_LEVEL`).
const LEVELS: u32 = 10;
/// How long a region file must stay unchanged before its page is built: pregeneration writes a
/// region for a minute or so while its band passes.
const SETTLE: Duration = Duration::from_secs(15);
/// How often the save is looked over again for regions that changed.
const RESCAN: Duration = Duration::from_secs(20);
/// Level-0 pages built before the levels above them are brought up to date.
const BATCH: usize = 16;
/// Pages kept in memory, about 100 KB each.
const CACHED_PAGES: usize = 160;
/// The builder works this long, then rests `REST`: it shares the cores with the game.
const WORK: Duration = Duration::from_millis(120);
const REST: Duration = Duration::from_millis(60);
/// Changes kept for the client at most.
const MAX_CHANGED: usize = 4096;
/// In the End, levels below this merge all their children (cells up to 64 blocks).
const END_UNION_LEVELS: u32 = 3;
const MAGIC: &[u8; 4] = b"HLP1";
/// In the folder's name too: pages of another format or rule are built again.
const FORMAT: u8 = 2;

type Key = (u32, i32, i32);

struct Page {
    cells: Vec<Option<Column>>,
}

#[derive(Default)]
struct PageCache {
    /// `None`: no page there (yet).
    pages: HashMap<Key, Option<Arc<Page>>>,
    order: VecDeque<Key>,
}

struct Pyramid {
    /// The dimension folder.
    root: PathBuf,
    dir: PathBuf,
    /// The block state and biome counts pages were written with: another registry reads them as
    /// other blocks, so their pages are built again.
    key: [u32; 2],
    cache: Mutex<PageCache>,
    /// Levels below this merge all their children rather than take their median: the End's.
    union_levels: u32,
    /// Region pages built and to build in the builder's current pass.
    progress: Mutex<Option<(usize, usize)>>,
    /// Seed pages in memory, by region: decorated chunks never saved (`seed`).
    seeds: Mutex<HashMap<(i32, i32), Seed>>,
}

/// A region's seed page: one column per chunk the generator decorated for far terrain alone.
struct Seed {
    cells: Vec<Option<Column>>,
    /// Changed since it was last written.
    dirty: bool,
}

/// Seed pages kept in memory once written.
const CACHED_SEEDS: usize = 48;
/// New far areas handed to far terrain per call at most, and calls at most this often, with
/// Gentle Refresh.
const GENTLE_CHANGES: usize = 6;
const GENTLE_EVERY: Duration = Duration::from_millis(300);

static PYRAMIDS: LazyLock<Mutex<HashMap<PathBuf, Arc<Pyramid>>>> = LazyLock::new(Default::default);
/// The dimension far terrain sampled last: the client's.
static ACTIVE: Mutex<Option<PathBuf>> = Mutex::new(None);
/// New pages' areas, in blocks, and the cell widths they changed: `Lod::refresh`'s arguments.
type Change = (PathBuf, [i32; 4], (i32, i32));
static CHANGED: Mutex<Vec<Change>> = Mutex::new(Vec::new());
/// Near the camera: a fine tile sampled last. Regions near it are built first.
static CENTER: [AtomicI32; 2] = [AtomicI32::new(0), AtomicI32::new(0)];

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Far areas whose pages changed since the last call, in the dimension sampled last:
/// `(area, widths)` for `Lod::refresh`.
pub fn take_changed() -> Vec<([i32; 4], (i32, i32))> {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut changed = lock(&CHANGED);
    if changed.is_empty() {
        return Vec::new();
    }
    let active = lock(&ACTIVE).clone();
    changed.retain(|(root, ..)| Some(root) == active.as_ref());
    if !h::on(&h::GENTLE_REFRESH) {
        return changed.drain(..).map(|(_, area, widths)| (area, widths)).collect();
    }
    // A few at a time, the same area once: each one samples and meshes its tiles again.
    let mut last = lock(&LAST);
    if last.is_some_and(|t| t.elapsed() < GENTLE_EVERY) {
        return Vec::new();
    }
    *last = Some(Instant::now());
    let mut out: Vec<([i32; 4], (i32, i32))> = Vec::new();
    while out.len() < GENTLE_CHANGES && !changed.is_empty() {
        let (_, area, widths) = changed.remove(0);
        if !out.iter().any(|&(a, w)| a == area && w == widths) {
            out.push((area, widths));
        }
    }
    out
}

/// Region pages built and to build, while the builder of the dimension sampled last is busy.
pub fn progress() -> Option<(usize, usize)> {
    let active = lock(&ACTIVE).clone()?;
    let pyramid = lock(&PYRAMIDS).get(&active)?.clone();
    *lock(&pyramid.progress)
}

/// `SavedLodSampler::grid`, after upstream: the saved chunks' cells upstream leaves to the
/// generator, from the pyramid (cells a chunk wide or more) or decoded (eight blocks, Reduced or
/// Mobile far detail). Cells without saved data keep the generator's columns.
pub(super) fn apply<G>(
    generator: &Persistent<G>,
    x: i32,
    z: i32,
    stride: i32,
    side: usize,
    columns: &mut [Column],
    approximate: bool,
) {
    if !h::on(&h::FAR_SAVED) {
        return;
    }
    if stride <= 16 {
        let half = stride * side as i32 / 2;
        CENTER[0].store(x + half, AtomicOrdering::Relaxed);
        CENTER[1].store(z + half, AtomicOrdering::Relaxed);
    }
    if stride == 8 && approximate {
        decoded(generator, x, z, stride, side, columns);
        return;
    }
    // Full far detail reads chunk-wide cells from the save itself (fresher than a page).
    if stride < 16 || (stride == 16 && !approximate) || stride.count_ones() != 1 {
        return;
    }
    let level = stride.trailing_zeros() - 4;
    if level >= LEVELS {
        return;
    }
    let pyramid = pyramid(generator);
    let (cx0, cz0) = (x.div_euclid(stride), z.div_euclid(stride));
    let mut last: Option<((i32, i32), Option<Arc<Page>>)> = None;
    for (index, column) in columns.iter_mut().enumerate().take(side * side) {
        let (cx, cz) = (cx0 + (index % side) as i32, cz0 + (index / side) as i32);
        let at = (cx.div_euclid(PAGE), cz.div_euclid(PAGE));
        let page = match &last {
            Some((key, page)) if *key == at => page.clone(),
            _ => {
                let page = pyramid.page(level, at.0, at.1);
                last = Some((at, page.clone()));
                page
            }
        };
        let local = (cz.rem_euclid(PAGE) * PAGE + cx.rem_euclid(PAGE)) as usize;
        if let Some(saved) = page.as_ref().and_then(|p| p.cells[local].as_ref()) {
            *column = saved.clone();
        }
    }
}

/// `SavedLodSampler::grid`'s fast path: a tile of cells `stride` blocks wide (32 or more) whose
/// every cell the pages hold, saved or seeded, comes from them whole, and the generator isn't
/// asked at all. After a sweep ("Nur Fernsicht") that is all of its area: far terrain loads from
/// the pages in a fraction of the time sampling took, at every join.
pub(super) fn page_grid<G>(
    generator: &Persistent<G>,
    x: i32,
    z: i32,
    stride: i32,
    side: usize,
) -> Option<Vec<Column>> {
    if !h::on(&h::FAR_SAVED) || stride < 32 || stride.count_ones() != 1 {
        return None;
    }
    let level = stride.trailing_zeros() - 4;
    if level >= LEVELS || x.rem_euclid(stride) != 0 || z.rem_euclid(stride) != 0 {
        return None;
    }
    let pyramid = pyramid(generator);
    let (cx0, cz0) = (x.div_euclid(stride), z.div_euclid(stride));
    let mut columns = Vec::with_capacity(side * side);
    let mut last: Option<((i32, i32), Arc<Page>)> = None;
    for index in 0..side * side {
        let (cx, cz) = (cx0 + (index % side) as i32, cz0 + (index / side) as i32);
        let at = (cx.div_euclid(PAGE), cz.div_euclid(PAGE));
        let page = match &last {
            Some((key, page)) if *key == at => page.clone(),
            _ => {
                let page = pyramid.page(level, at.0, at.1)?;
                last = Some((at, page.clone()));
                page
            }
        };
        let local = (cz.rem_euclid(PAGE) * PAGE + cx.rem_euclid(PAGE)) as usize;
        columns.push(page.cells[local].clone()?);
    }
    Some(columns)
}

/// Blocks that neither block motion nor are fluids, which saved far terrain keeps all the same:
/// snow layers, or snowy ground far away turns green where far terrain starts (the client keeps
/// them in the chunks it summarizes itself, sunrise-client-render's `lod.rs`).
pub(super) fn kept_too(name: &str) -> bool {
    matches!(name, "minecraft:snow" | "minecraft:powder_snow")
}

/// `SavedLodSampler::drain_details`: a chunk the generator decorated for far terrain alone (not
/// saved) goes into its region's seed page.
pub(super) fn seed<G>(generator: &Persistent<G>, key: (i32, i32), columns: &[Column; 256]) {
    if h::on(&h::FAR_SAVED) {
        pyramid(generator).seed(key, columns);
    }
}

/// Whether far terrain samples the End.
pub(super) fn is_end<G>(generator: &Persistent<G>) -> bool {
    generator.save.root.file_name().is_some_and(|name| name == "the_end")
}

/// Whether `SavedLodSampler::grid` takes the End's cells `stride` blocks wide as the union of
/// four samples (`end_union`): the wide ones, with the Handy page's switch.
pub(super) fn end_fine<G>(_generator: &Persistent<G>, stride: i32) -> bool {
    stride > h::END_FINE_FROM && h::on(&h::END_ISLANDS_FINE)
}

/// The End's far cells, always sampled exactly: Reduced and Mobile far detail
/// (`approximate`) search the density on a 64-block lattice first and sample only the band
/// around what it found, and islands thinner than that step are missed: past the saved chunks
/// the End's far terrain ended in a hard line, with nothing beyond.
pub(super) fn end_grid(
    inner: &mut dyn sunrise_level::chunk_streamer::LodSampler,
    approximate: bool,
    union: bool,
    [x, z]: [i32; 2],
    stride: i32,
    side: usize,
) -> Vec<Column> {
    if approximate {
        inner.set_approximate(false);
    }
    let columns = if union {
        end_union(inner, x, z, stride, side)
    } else {
        inner.grid(x, z, stride, side)
    };
    if approximate {
        inner.set_approximate(true);
    }
    columns
}

/// `side` x `side` cells `stride` wide from (`x`, `z`), each the union of the four samples of
/// its quarters: an island under any of them stays. Empty when sampling failed, as `grid`.
pub(super) fn end_union(
    inner: &mut dyn sunrise_level::chunk_streamer::LodSampler,
    x: i32,
    z: i32,
    stride: i32,
    side: usize,
) -> Vec<Column> {
    let fine_side = side * 2;
    let fine = inner.grid(x, z, stride / 2, fine_side);
    if fine.len() != fine_side * fine_side {
        return fine;
    }
    let mut scratch: Box<[Column; 256]> = Box::new(std::array::from_fn(|_| Column::default()));
    let mut out = Vec::with_capacity(side * side);
    // Cells as wide as the pages' median levels (`END_UNION_LEVELS`) keep an island only where
    // two of the four samples hold one, as the pages do: one in four made the far End a solid
    // carpet beside the sparse islands the pages showed.
    let need = if stride >= 16 << END_UNION_LEVELS { 2 } else { 1 };
    for cz in 0..side {
        for cx in 0..side {
            let at = |dx: usize, dz: usize| &fine[(cz * 2 + dz) * fine_side + cx * 2 + dx];
            let mut held = 0;
            for (slot, (dx, dz)) in [(0, 0), (1, 0), (0, 1), (1, 1)].into_iter().enumerate() {
                let column = at(dx, dz);
                held += usize::from(!column.spans.is_empty());
                scratch[[0, 1, 16, 17][slot]] = column.clone();
            }
            out.push(if held >= need {
                Column::reduced(&scratch, 0, 0, 2)
            } else {
                Column::default()
            });
        }
    }
    out
}

/// Makes a far terrain sampler of its own for a dimension: decoration threads included.
type Factory = Arc<dyn Fn() -> Box<dyn sunrise_level::chunk_streamer::LodSampler> + Send + Sync>;
/// The dimension far terrain sampled last, and how to make a sampler for it (`offer`).
static FACTORY: Mutex<Option<(PathBuf, Factory)>> = Mutex::new(None);

/// `Persistent::lod_sampler`: far terrain starts in a dimension, so a sweep can run there.
pub(super) fn offer<G: ChunkGenerator>(generator: &Arc<Persistent<G>>) {
    let made = generator.clone();
    let factory: Factory = Arc::new(move || ChunkGenerator::lod_sampler(made.clone()));
    *lock(&FACTORY) = Some((generator.save.root.clone(), factory));
}

/// A sweep's progress: chunks done and in all (0 for an endless one), chunks newly decorated
/// and their rate, how far out it is (blocks), the storage left, and whether it ended.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sweep {
    pub done: usize,
    pub total: usize,
    pub new: usize,
    pub per_second: f32,
    pub radius: u32,
    pub free_bytes: u64,
    pub finished: bool,
    /// It stopped because storage ran low (`SWEEP_FREE_MIN`).
    pub out_of_space: bool,
}

/// An endless sweep stops when the phone has less than this free.
const SWEEP_FREE_MIN: u64 = 4_000_000_000;
/// Blocks to the world border: an endless sweep ends there.
const WORLD_BORDER: i32 = 29_999_984;

static SWEEP: Mutex<Option<Sweep>> = Mutex::new(None);
static SWEEP_CANCEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Chunks a sweep keeps asked for: 32 of the decoration's 8x8 batches, a few seconds of work for
/// every thread.
const SWEEP_WINDOW: usize = 2048;
/// A sweep asks for its window again at most this often when it grew.
const SWEEP_ASK: Duration = Duration::from_millis(400);
/// A step that brings nothing back this long is given up.
const SWEEP_STALL: Duration = Duration::from_secs(120);

/// The dimension's name far terrain shows now (its save folder), if it started.
pub fn sweep_dimension() -> Option<String> {
    lock(&FACTORY)
        .as_ref()
        .and_then(|(root, _)| root.file_name()?.to_str().map(str::to_owned))
}

/// Vorrendern's "nur Fernsicht": every chunk within `radius` blocks of 0, 0 in the dimension far
/// terrain shows is decorated for far terrain, nearest first, with every decoration thread, and
/// kept (the generator's far cache and the seed pages), never saved as a chunk. False when far
/// terrain hasn't started there yet (LOD Distance off) or a sweep runs.
pub fn sweep_start(radius: u32) -> bool {
    let Some((root, factory)) = lock(&FACTORY).clone() else {
        return false;
    };
    let mut sweep = lock(&SWEEP);
    if sweep.is_some_and(|s| !s.finished) {
        return false;
    }
    // Radius 0: endless, ring after ring of decoration batches until stopped, storage runs low
    // or the world border.
    let chunks: Box<dyn Iterator<Item = (i32, i32)> + Send> = if radius == 0 {
        Box::new(rings())
    } else {
        let r = (radius as i32 / 16).max(1);
        let mut chunks: Vec<(i32, i32)> = (-r..=r)
            .flat_map(|z| (-r..=r).map(move |x| (x, z)))
            .filter(|&(x, z)| {
                i64::from(x) * i64::from(x) + i64::from(z) * i64::from(z)
                    <= i64::from(r) * i64::from(r)
            })
            .collect();
        // Nearest first, a decoration batch (8 x 8 chunks) together.
        chunks.sort_by_key(|&(x, z)| {
            let (bx, bz) = (x.div_euclid(8), z.div_euclid(8));
            (i64::from(bx) * i64::from(bx) + i64::from(bz) * i64::from(bz), bx, bz, z, x)
        });
        Box::new(chunks.into_iter())
    };
    let total = if radius == 0 {
        0
    } else {
        let r = f64::from(radius) / 16.0;
        (std::f64::consts::PI * r * r) as usize
    };
    *sweep = Some(Sweep {
        total,
        ..Sweep::default()
    });
    drop(sweep);
    SWEEP_CANCEL.store(false, AtomicOrdering::Relaxed);
    h::set(&h::SWEEP, true);
    let spawned = std::thread::Builder::new()
        .name("handy-sweep".into())
        .spawn(move || {
            run_sweep(factory, root, chunks);
            h::set(&h::SWEEP, false);
            if let Some(s) = lock(&SWEEP).as_mut() {
                s.finished = true;
            }
        });
    if spawned.is_err() {
        h::set(&h::SWEEP, false);
        *lock(&SWEEP) = None;
        return false;
    }
    true
}

thread_local! {
    /// This thread runs a sweep: its chunks go to the seed pages alone.
    static SWEEPING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether this thread runs a sweep (`SavedLodSampler::drain_details` asks).
pub(super) fn in_sweep() -> bool {
    SWEEPING.with(std::cell::Cell::get)
}

/// Every chunk ring after ring of 8 x 8 batches around 0, 0 (square rings), out to the world
/// border.
fn rings() -> impl Iterator<Item = (i32, i32)> + Send {
    (0..=WORLD_BORDER / 128).flat_map(|ring| {
        let edge: Vec<(i32, i32)> = if ring == 0 {
            vec![(0, 0), (-1, 0), (0, -1), (-1, -1)]
        } else {
            let (lo, hi) = (-ring - 1, ring);
            (lo..=hi)
                .flat_map(move |b| [(b, lo), (b, hi), (lo, b), (hi, b)])
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect()
        };
        edge.into_iter().flat_map(|(bx, bz)| {
            (0..64).map(move |i| (bx * 8 + i % 8, bz * 8 + i / 8))
        })
    })
}

fn run_sweep(
    factory: Factory,
    root: PathBuf,
    mut chunks: Box<dyn Iterator<Item = (i32, i32)> + Send>,
) {
    SWEEPING.with(|s| s.set(true));
    let mut sampler = factory();
    let pyramid = lock(&PYRAMIDS).get(&root).cloned();
    let mut known = Known::default();
    let began = Instant::now();
    let mut done = 0;
    // Chunks skipped as known: they don't count toward the rate, or a sweep started again
    // showed tens of thousands a second and a few minutes left.
    let mut skipped = 0;
    let mut radius = 0;
    let mut free = u64::MAX;
    let mut looked_free: Option<Instant> = None;
    let mut pending: std::collections::HashSet<(i32, i32)> = std::collections::HashSet::new();
    let mut heard = Instant::now();
    let mut asked: Option<Instant> = None;
    loop {
        if SWEEP_CANCEL.load(AtomicOrdering::Relaxed) {
            return;
        }
        // Keep a window of chunks asked for, so every decoration thread always has a batch: a
        // step at a time, the threads waited for the step's slowest batch, and three of the
        // phone's eight cores idled. Chunks the pages hold already (saved, or an earlier sweep)
        // are skipped, so a sweep started again goes on where the last one stopped.
        // The storage left, now and then: an endless sweep stops well before it runs out.
        if looked_free.is_none_or(|t| t.elapsed() >= Duration::from_secs(30)) {
            looked_free = Some(Instant::now());
            free = fs4::available_space(&root).unwrap_or(u64::MAX);
            if free < SWEEP_FREE_MIN {
                log::warn!("Handy: Fernsicht-Lauf: Speicher fast voll, Stopp");
                if let Some(s) = lock(&SWEEP).as_mut() {
                    s.out_of_space = true;
                    s.free_bytes = free;
                }
                return;
            }
        }
        let before = pending.len();
        while pending.len() < SWEEP_WINDOW {
            let Some(key) = chunks.next() else {
                break;
            };
            radius = radius.max(key.0.unsigned_abs().max(key.1.unsigned_abs()) * 16);
            if pyramid.as_ref().is_some_and(|p| known.holds(p, key)) {
                done += 1;
                skipped += 1;
            } else {
                pending.insert(key);
            }
        }
        if pending.is_empty() {
            break;
        }
        if pending.len() > before && asked.is_none_or(|t| t.elapsed() >= SWEEP_ASK)
            || asked.is_none_or(|t| t.elapsed() >= Duration::from_secs(2))
        {
            let wanted: Vec<_> = pending.iter().copied().collect();
            sampler.request_detail(&wanted, [0, 0]);
            asked = Some(Instant::now());
        }
        let details = sampler.drain_details();
        if !details.is_empty() {
            heard = Instant::now();
        }
        for (key, _) in details {
            if pending.remove(&key) {
                done += 1;
            }
        }
        if heard.elapsed() > SWEEP_STALL {
            log::warn!("Handy: Fernsicht-Lauf: {} Chunks kamen nicht", pending.len());
            done += pending.len();
            pending.clear();
            heard = Instant::now();
        }
        if let Some(s) = lock(&SWEEP).as_mut() {
            s.done = done;
            s.new = done - skipped;
            s.per_second = (done - skipped) as f32 / began.elapsed().as_secs_f32().max(0.1);
            s.radius = radius;
            s.free_bytes = free;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if let Some(s) = lock(&SWEEP).as_mut() {
        s.done = s.total;
    }
}

/// Which chunks of a region the pages hold already (saved, or seeded by an earlier sweep), the
/// last few regions asked about.
#[derive(Default)]
struct Known {
    regions: HashMap<(i32, i32), Vec<bool>>,
}

impl Known {
    fn holds(&mut self, pyramid: &Pyramid, (x, z): (i32, i32)) -> bool {
        let region = (x.div_euclid(PAGE), z.div_euclid(PAGE));
        if !self.regions.contains_key(&region) {
            if self.regions.len() >= 64 {
                self.regions.clear();
            }
            let page = pyramid.page(0, region.0, region.1);
            let seed = pyramid.seed_cells(region);
            let cells = (0..CELLS)
                .map(|i| {
                    page.as_ref().is_some_and(|p| p.cells[i].is_some())
                        || seed.as_ref().is_some_and(|s| s[i].is_some())
                })
                .collect();
            self.regions.insert(region, cells);
        }
        self.regions[&region][(z.rem_euclid(PAGE) * PAGE + x.rem_euclid(PAGE)) as usize]
    }
}

/// The sweep's progress, `None` when none ran.
pub fn sweep_progress() -> Option<Sweep> {
    *lock(&SWEEP)
}

/// Stops the sweep; what is done stays.
pub fn sweep_cancel() {
    SWEEP_CANCEL.store(true, AtomicOrdering::Relaxed);
}

/// Forgets a finished sweep's progress.
pub fn sweep_clear() {
    let mut sweep = lock(&SWEEP);
    if sweep.is_some_and(|s| s.finished) {
        *sweep = None;
    }
}

/// Cells narrower than a chunk, from saved chunks as upstream reads them at Full far detail.
fn decoded<G>(
    generator: &Persistent<G>,
    x: i32,
    z: i32,
    stride: i32,
    side: usize,
    columns: &mut [Column],
) {
    for (index, column) in columns.iter_mut().enumerate().take(side * side) {
        let (wx, wz) = (
            x + (index % side) as i32 * stride,
            z + (index / side) as i32 * stride,
        );
        if let Some(saved) = generator.save.lod_surfaces_shared(
            wx >> 4,
            wz >> 4,
            &generator.registry,
            &generator.biomes,
        ) {
            *column = Column::reduced(
                &saved,
                (wx & 15) as usize,
                (wz & 15) as usize,
                stride as usize,
            );
        }
    }
}

/// The dimension's pyramid, its builder started with it.
fn pyramid<G>(generator: &Persistent<G>) -> Arc<Pyramid> {
    let root = &generator.save.root;
    {
        let mut active = lock(&ACTIVE);
        if active.as_ref() != Some(root) {
            *active = Some(root.clone());
        }
    }
    let mut all = lock(&PYRAMIDS);
    if let Some(pyramid) = all.get(root) {
        return pyramid.clone();
    }
    let key = [
        generator.registry.registry.len() as u32,
        generator.biomes.list.len() as u32,
    ];
    let pyramid = Arc::new(Pyramid {
        root: root.clone(),
        // Pages of another format or registry lie in a folder of their own: built again.
        dir: (root.join("data").join("handy_lod")).join(format!("v{FORMAT}-{}-{}", key[0], key[1])),
        key,
        union_levels: if root.file_name().is_some_and(|name| name == "the_end") {
            END_UNION_LEVELS
        } else {
            0
        },
        cache: Mutex::default(),
        progress: Mutex::new(None),
        seeds: Mutex::default(),
    });
    all.insert(root.clone(), pyramid.clone());
    let builder = Builder {
        pyramid: pyramid.clone(),
        save: Arc::downgrade(&generator.save),
        assets: generator.registry.clone(),
        biomes: generator.biomes.clone(),
        worked: Instant::now(),
    };
    let spawned = std::thread::Builder::new()
        .name("handy-lod".into())
        .spawn(move || builder.run());
    if let Err(e) = spawned {
        log::warn!("Handy: Fernsicht-Bauer startet nicht: {e}");
    }
    pyramid
}

impl Pyramid {
    fn path(&self, (level, px, pz): Key) -> PathBuf {
        self.dir
            .join(format!("k{level}"))
            .join(format!("{px}.{pz}.bin"))
    }
    fn page(&self, level: u32, px: i32, pz: i32) -> Option<Arc<Page>> {
        let key = (level, px, pz);
        if let Some(page) = lock(&self.cache).pages.get(&key) {
            return page.clone();
        }
        let page = fs::read(self.path(key))
            .ok()
            .and_then(|bytes| decode(&bytes, level, self.key))
            .map(Arc::new);
        self.remember(key, page.clone());
        page
    }
    fn remember(&self, key: Key, page: Option<Arc<Page>>) {
        let mut cache = lock(&self.cache);
        if cache.pages.insert(key, page).is_none() {
            cache.order.push_back(key);
        }
        while cache.order.len() > CACHED_PAGES {
            if let Some(old) = cache.order.pop_front() {
                cache.pages.remove(&old);
            }
        }
    }
    fn store(&self, key: Key, cells: Vec<Option<Column>>) {
        let path = self.path(key);
        let written = path
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| {
                let temporary = path.with_extension("tmp");
                write_whole(&temporary, &path, &encode(&cells, key.0, self.key))
            });
        if let Err(e) = written {
            log::warn!("Handy: Fernsicht-Seite {} schreiben: {e}", path.display());
        }
        self.remember(key, Some(Arc::new(Page { cells })));
        let size = (PAGE * 16) << key.0;
        let width = 16 << key.0;
        let mut changed = lock(&CHANGED);
        // Nobody takes them (far terrain turned off meanwhile): the oldest go.
        if changed.len() >= MAX_CHANGED {
            changed.drain(..MAX_CHANGED / 2);
        }
        changed.push((
            self.root.clone(),
            [
                key.1 * size,
                key.2 * size,
                (key.1 + 1) * size,
                (key.2 + 1) * size,
            ],
            (width, width),
        ));
    }
}

impl Pyramid {
    fn seed_path(&self, (rx, rz): (i32, i32)) -> PathBuf {
        self.dir.join("seed").join(format!("{rx}.{rz}.bin"))
    }
    /// A chunk decorated for far terrain alone: its column into its region's seed page.
    fn seed(&self, (x, z): (i32, i32), columns: &[Column; 256]) {
        let region = (x.div_euclid(PAGE), z.div_euclid(PAGE));
        let mut seeds = lock(&self.seeds);
        let seed = seeds.entry(region).or_insert_with(|| Seed {
            cells: fs::read(self.seed_path(region))
                .ok()
                .and_then(|bytes| decode(&bytes, 0, self.key))
                .map_or_else(|| vec![None; CELLS], |page| page.cells),
            dirty: false,
        });
        seed.cells[(z.rem_euclid(PAGE) * PAGE + x.rem_euclid(PAGE)) as usize] =
            Some(Column::reduced(columns, 0, 0, 16));
        seed.dirty = true;
    }
    /// Writes the seed pages changed since; the clean ones beyond `CACHED_SEEDS` leave memory.
    fn flush_seeds(&self) {
        let dirty: Vec<((i32, i32), Vec<u8>)> = {
            let mut seeds = lock(&self.seeds);
            let out = seeds
                .iter_mut()
                .filter(|(_, seed)| seed.dirty)
                .map(|(&region, seed)| {
                    seed.dirty = false;
                    (region, encode(&seed.cells, 0, self.key))
                })
                .collect();
            if seeds.len() > CACHED_SEEDS {
                let clean: Vec<_> = seeds
                    .iter()
                    .filter(|(_, seed)| !seed.dirty)
                    .map(|(&region, _)| region)
                    .collect();
                for region in clean.into_iter().take(seeds.len() - CACHED_SEEDS) {
                    seeds.remove(&region);
                }
            }
            out
        };
        for (region, bytes) in dirty {
            let path = self.seed_path(region);
            let written = path
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| write_whole(&path.with_extension("tmp"), &path, &bytes));
            if let Err(e) = written {
                log::warn!("Handy: Fernsicht-Samen {} schreiben: {e}", path.display());
            }
        }
    }
    /// A region's seed cells: from memory, else from its file.
    fn seed_cells(&self, region: (i32, i32)) -> Option<Vec<Option<Column>>> {
        if let Some(seed) = lock(&self.seeds).get(&region) {
            return Some(seed.cells.clone());
        }
        fs::read(self.seed_path(region))
            .ok()
            .and_then(|bytes| decode(&bytes, 0, self.key))
            .map(|page| page.cells)
    }
    /// Forgets every page, in memory and on disk: they are built again from the save.
    fn clear(&self) {
        lock(&self.cache).pages.clear();
        lock(&self.cache).order.clear();
        lock(&self.seeds).clear();
        if let Err(e) = fs::remove_dir_all(&self.dir)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            log::warn!("Handy: Fernsicht-Speicher löschen: {e}");
        }
        let mut changed = lock(&CHANGED);
        changed.push((
            self.root.clone(),
            [-30_000_000, -30_000_000, 30_000_000, 30_000_000],
            (16, 16 << LEVELS),
        ));
    }
    /// The bytes of the dimension's pages on disk.
    fn size(&self) -> u64 {
        fn walk(dir: &Path) -> u64 {
            let Ok(entries) = fs::read_dir(dir) else {
                return 0;
            };
            entries
                .flatten()
                .map(|entry| match entry.metadata() {
                    Ok(m) if m.is_dir() => walk(&entry.path()),
                    Ok(m) => m.len(),
                    Err(_) => 0,
                })
                .sum()
        }
        walk(&self.dir)
    }
    fn is_active(&self) -> bool {
        lock(&ACTIVE).as_ref() == Some(&self.root)
    }
}

/// Writes `bytes` to `path` whole: a temporary file beside it, synced, then renamed over it, so a
/// crash or an empty battery leaves the old page or none, never half of one.
fn write_whole(temporary: &Path, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let result = (|| {
        let mut file = fs::File::create(temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

struct Builder {
    pyramid: Arc<Pyramid>,
    /// The level's save: the builder stops once the world is closed.
    save: Weak<SaveDir>,
    assets: Arc<crate::assets::Assets>,
    biomes: Arc<Biomes>,
    worked: Instant,
}

impl Builder {
    fn run(mut self) {
        while self.pass() {
            let rested = Instant::now();
            while rested.elapsed() < RESCAN {
                if self.save.strong_count() == 0 {
                    break;
                }
                // The Handy page asked to delete the pages of the dimension far terrain shows.
                if self.pyramid.is_active() && h::FAR_STORE_DELETE.swap(false, AtomicOrdering::Relaxed)
                {
                    self.pyramid.clear();
                    h::FAR_STORE_BYTES.store(0, AtomicOrdering::Relaxed);
                    break;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            if self.save.strong_count() == 0 {
                break;
            }
        }
        *lock(&self.pyramid.progress) = None;
        // Seeds not written yet: the next session builds their pages.
        self.pyramid.flush_seeds();
        let mut all = lock(&PYRAMIDS);
        if all
            .get(&self.pyramid.root)
            .is_some_and(|p| Arc::ptr_eq(p, &self.pyramid))
        {
            all.remove(&self.pyramid.root);
        }
    }
    /// Builds every stale page once; false once the world is closed.
    fn pass(&mut self) -> bool {
        self.pyramid.flush_seeds();
        let now = SystemTime::now();
        let mut stale: Vec<(i32, i32)> = regions(&self.pyramid.root.join("region"))
            .into_iter()
            .filter(|&(rx, rz, changed)| {
                now.duration_since(changed).is_ok_and(|age| age >= SETTLE)
                    && modified(&self.pyramid.path((0, rx, rz))).is_none_or(|page| page < changed)
            })
            .map(|(rx, rz, _)| (rx, rz))
            .collect();
        // Regions whose seed page is newer than their page.
        for (rx, rz, changed) in pages(&self.pyramid.dir.join("seed")) {
            if !stale.contains(&(rx, rz))
                && now.duration_since(changed).is_ok_and(|age| age >= SETTLE)
                && modified(&self.pyramid.path((0, rx, rz))).is_none_or(|page| page < changed)
            {
                stale.push((rx, rz));
            }
        }
        let center = [
            CENTER[0].load(AtomicOrdering::Relaxed) >> 9,
            CENTER[1].load(AtomicOrdering::Relaxed) >> 9,
        ];
        stale.sort_by_key(|&(rx, rz)| {
            i64::from(rx - center[0]).pow(2) + i64::from(rz - center[1]).pow(2)
        });
        let total = stale.len();
        for (done, &(rx, rz)) in stale.iter().enumerate() {
            *lock(&self.pyramid.progress) = Some((done, total));
            let Some(save) = self.save.upgrade() else {
                return false;
            };
            let cells = self.region(&save, rx, rz);
            drop(save);
            self.pyramid.store((0, rx, rz), cells);
            if (done + 1) % BATCH == 0 {
                self.levels();
            }
        }
        self.levels();
        *lock(&self.pyramid.progress) = None;
        if self.pyramid.is_active() {
            h::FAR_STORE_BYTES.store(self.pyramid.size(), AtomicOrdering::Relaxed);
        }
        self.save.strong_count() > 0
    }
    /// A region's level-0 page: each saved chunk's footprint as one column.
    fn region(&mut self, save: &SaveDir, rx: i32, rz: i32) -> Vec<Option<Column>> {
        let mut cells = vec![None; CELLS];
        for [x, z] in save.saved_region_chunks(rx, rz).unwrap_or_default() {
            if let Some(columns) = save.lod_surfaces(x, z, &self.assets, &self.biomes) {
                cells[((z & 31) * PAGE + (x & 31)) as usize] =
                    Some(Column::reduced(&columns, 0, 0, 16));
            }
            self.share_cores();
        }
        // Chunks never saved but decorated for far terrain: where no saved one is.
        if let Some(seed) = self.pyramid.seed_cells((rx, rz)) {
            for (cell, seeded) in cells.iter_mut().zip(seed) {
                if cell.is_none() {
                    *cell = seeded;
                }
            }
        }
        cells
    }
    fn share_cores(&mut self) {
        if self.worked.elapsed() >= WORK {
            std::thread::sleep(REST);
            self.worked = Instant::now();
        }
    }
    /// Pages above a level that changed since they were built, level by level.
    fn levels(&mut self) {
        for level in 1..LEVELS {
            let below = self.pyramid.dir.join(format!("k{}", level - 1));
            let mut newest: HashMap<(i32, i32), SystemTime> = HashMap::new();
            for (px, pz, changed) in pages(&below) {
                let parent = (px.div_euclid(2), pz.div_euclid(2));
                let entry = newest.entry(parent).or_insert(changed);
                *entry = (*entry).max(changed);
            }
            for ((px, pz), changed) in newest {
                if modified(&self.pyramid.path((level, px, pz))).is_some_and(|page| page >= changed)
                {
                    continue;
                }
                let cells = self.parent(level, px, pz);
                self.pyramid.store((level, px, pz), cells);
                self.share_cores();
            }
        }
    }
    /// A page of level `level` from the four pages under it.
    fn parent(&self, level: u32, px: i32, pz: i32) -> Vec<Option<Column>> {
        let children: [[Option<Arc<Page>>; 2]; 2] = std::array::from_fn(|b| {
            std::array::from_fn(|a| {
                (self.pyramid).page(level - 1, px * 2 + a as i32, pz * 2 + b as i32)
            })
        });
        let mut cells = vec![None; CELLS];
        let mut kids = Vec::with_capacity(4);
        let union = level < self.pyramid.union_levels;
        let mut scratch: Box<[Column; 256]> = Box::new(std::array::from_fn(|_| Column::default()));
        for cz in 0..PAGE {
            for cx in 0..PAGE {
                kids.clear();
                for b in 0..2 {
                    for a in 0..2 {
                        let (gx, gz) = (cx * 2 + a, cz * 2 + b);
                        let page = &children[(gz / PAGE) as usize][(gx / PAGE) as usize];
                        let local = ((gz % PAGE) * PAGE + gx % PAGE) as usize;
                        if let Some(cell) = page.as_ref().and_then(|p| p.cells[local].as_ref()) {
                            kids.push(cell);
                        }
                    }
                }
                cells[(cz * PAGE + cx) as usize] = if union {
                    merge(&kids, &mut scratch)
                } else {
                    pick(&mut kids)
                };
            }
        }
        cells
    }
}

/// The upper median of a cell's saved children by height; none under half of it saved.
fn pick(kids: &mut [&Column]) -> Option<Column> {
    if kids.len() < 2 {
        return None;
    }
    kids.sort_by_key(|column| std::cmp::Reverse(top(column)));
    Some(kids[1].clone())
}

/// All of a cell's saved children in one column, as upstream merges a chunk's footprint.
fn merge(kids: &[&Column], scratch: &mut [Column; 256]) -> Option<Column> {
    if kids.is_empty() {
        return None;
    }
    for (i, slot) in [0, 1, 16, 17].into_iter().enumerate() {
        scratch[slot] = kids.get(i).map_or_else(Column::default, |&kid| kid.clone());
    }
    Some(Column::reduced(scratch, 0, 0, 2))
}

fn top(column: &Column) -> i32 {
    column
        .spans
        .iter()
        .map(|span| i32::from(span.max))
        .max()
        .unwrap_or(i32::MIN)
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// `r.X.Z.mca` files with data, and when they last changed.
fn regions(dir: &Path) -> Vec<(i32, i32, SystemTime)> {
    named(dir, "r.", ".mca", |m| m.len() > 0)
}

/// Pages `X.Z.bin` of a level.
fn pages(dir: &Path) -> Vec<(i32, i32, SystemTime)> {
    named(dir, "", ".bin", |_| true)
}

fn named(
    dir: &Path,
    prefix: &str,
    suffix: &str,
    keep: impl Fn(&fs::Metadata) -> bool,
) -> Vec<(i32, i32, SystemTime)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?.strip_prefix(prefix)?.strip_suffix(suffix)?;
            let (x, z) = name.split_once('.')?;
            let meta = entry.metadata().ok()?;
            keep(&meta).then_some(())?;
            Some((x.parse().ok()?, z.parse().ok()?, meta.modified().ok()?))
        })
        .collect()
}

/// A page as written: deflated (pages and seeds of a whole End sweep would fill gigabytes),
/// marked `PACKED` apart from the plain pages of earlier builds, which still read.
fn encode(cells: &[Option<Column>], level: u32, key: [u32; 2]) -> Vec<u8> {
    use std::io::Write as _;
    let raw = encode_raw(cells, level, key);
    let mut out = PACKED.to_vec();
    let mut deflate = flate2::write::DeflateEncoder::new(&mut out, flate2::Compression::fast());
    if deflate.write_all(&raw).is_err() || deflate.finish().is_err() {
        return raw;
    }
    out
}

/// The mark of a deflated page.
const PACKED: &[u8; 4] = b"HLZ1";

fn encode_raw(cells: &[Option<Column>], level: u32, key: [u32; 2]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + cells.len() * 40);
    out.extend_from_slice(MAGIC);
    out.push(FORMAT);
    out.push(level as u8);
    out.extend_from_slice(&key[0].to_le_bytes());
    out.extend_from_slice(&key[1].to_le_bytes());
    for cell in cells {
        let Some(column) = cell else {
            out.push(0);
            continue;
        };
        out.push(1);
        let spans = &column.spans[..column.spans.len().min(usize::from(u16::MAX))];
        out.extend_from_slice(&(spans.len() as u16).to_le_bytes());
        for span in spans {
            out.extend_from_slice(&span.min.to_le_bytes());
            out.extend_from_slice(&span.max.to_le_bytes());
            out.extend_from_slice(&span.state.0.to_le_bytes());
            out.extend_from_slice(&span.biome.to_le_bytes());
            out.extend_from_slice(&span.light.to_le_bytes());
        }
    }
    out
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let part = self.bytes.get(self.at..self.at + n)?;
        self.at += n;
        Some(part)
    }
    fn word(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
}

fn decode(bytes: &[u8], level: u32, key: [u32; 2]) -> Option<Page> {
    if let Some(packed) = bytes.strip_prefix(PACKED) {
        use std::io::Read as _;
        let mut raw = Vec::with_capacity(packed.len() * 4);
        flate2::read::DeflateDecoder::new(packed)
            .read_to_end(&mut raw)
            .ok()?;
        return decode(&raw, level, key);
    }
    let mut r = Reader { bytes, at: 0 };
    if r.take(4)? != MAGIC || r.take(1)? != [FORMAT] || r.take(1)? != [level as u8] {
        return None;
    }
    if r.word()? != key[0] || r.word()? != key[1] {
        return None;
    }
    let mut cells = Vec::with_capacity(CELLS);
    for _ in 0..CELLS {
        if r.take(1)? == [0] {
            cells.push(None);
            continue;
        }
        let count = u16::from_le_bytes(r.take(2)?.try_into().ok()?);
        let mut spans = Spans::with_capacity(usize::from(count));
        for _ in 0..count {
            let s = r.take(12)?;
            spans.push(Span {
                min: i16::from_le_bytes([s[0], s[1]]),
                max: i16::from_le_bytes([s[2], s[3]]),
                state: BlockStateId(u32::from_le_bytes([s[4], s[5], s[6], s[7]])),
                biome: u16::from_le_bytes([s[8], s[9]]),
                light: u16::from_le_bytes([s[10], s[11]]),
            });
        }
        cells.push(Some(Column {
            surface: None,
            spans,
        }));
    }
    Some(Page { cells })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(top: i16, state: u32) -> Column {
        let mut spans = Spans::new();
        spans.push(Span {
            min: 0,
            max: top,
            state: BlockStateId(state),
            biome: 3,
            light: 240,
        });
        Column {
            surface: None,
            spans,
        }
    }

    #[test]
    fn pages_read_back_as_written() {
        let mut cells = vec![None; CELLS];
        cells[0] = Some(column(64, 7));
        cells[CELLS - 1] = Some(Column::default());
        let bytes = encode(&cells, 2, [10, 20]);
        let page = decode(&bytes, 2, [10, 20]).expect("decodes");
        assert_eq!(page.cells, cells);
        assert!(decode(&bytes, 3, [10, 20]).is_none(), "another level");
        assert!(decode(&bytes, 2, [11, 20]).is_none(), "another registry");
        assert!(
            decode(&bytes[..bytes.len() - 1], 2, [10, 20]).is_none(),
            "cut short"
        );
    }

    #[test]
    fn a_cell_keeps_what_half_of_it_holds() {
        let (low, high, void) = (column(60, 1), column(120, 2), Column::default());
        assert_eq!(pick(&mut [&low]), None, "a quarter saved");
        assert_eq!(
            pick(&mut [&low, &high, &low, &low]).map(|c| top(&c)),
            Some(60)
        );
        assert_eq!(
            pick(&mut [&high, &high, &low, &low]).map(|c| top(&c)),
            Some(120)
        );
        assert_eq!(
            pick(&mut [&void, &high, &void, &void]),
            Some(void.clone()),
            "a lone spike"
        );
        let mut scratch: Box<[Column; 256]> = Box::new(std::array::from_fn(|_| Column::default()));
        let island = merge(&[&void, &high, &void], &mut scratch).expect("merged");
        assert_eq!(
            top(&island),
            120,
            "an island under a quarter of the cell stays"
        );
        assert_eq!(merge(&[], &mut scratch), None);
    }
}
