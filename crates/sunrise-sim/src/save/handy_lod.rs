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
//! over new pages are sampled again (`take_changed`, read by the client's world update).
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
use sunrise_level::lod_data::{Column, Span, Spans};

/// Cells a page side: a level-0 page is one region file.
const PAGE: i32 = 32;
const CELLS: usize = (PAGE * PAGE) as usize;
/// Levels 0..LEVELS: cells of one chunk up to 64 (1024 blocks, upstream's coarsest far cells).
const LEVELS: u32 = 7;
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
}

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
    let mut changed = lock(&CHANGED);
    if changed.is_empty() {
        return Vec::new();
    }
    let active = lock(&ACTIVE).clone();
    let out = changed
        .iter()
        .filter(|(root, ..)| Some(root) == active.as_ref())
        .map(|&(_, area, widths)| (area, widths))
        .collect();
    changed.clear();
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

/// Blocks that neither block motion nor are fluids, which saved far terrain keeps all the same:
/// snow layers, or snowy ground far away turns green where far terrain starts (the client keeps
/// them in the chunks it summarizes itself, sunrise-client-render's `lod.rs`).
pub(super) fn kept_too(name: &str) -> bool {
    matches!(name, "minecraft:snow" | "minecraft:powder_snow")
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
                let mut file = fs::File::create(&temporary)?;
                file.write_all(&encode(&cells, key.0, self.key))?;
                drop(file);
                fs::rename(&temporary, &path)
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
                std::thread::sleep(Duration::from_secs(1));
            }
            if self.save.strong_count() == 0 {
                break;
            }
        }
        *lock(&self.pyramid.progress) = None;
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
        let now = SystemTime::now();
        let mut stale: Vec<(i32, i32)> = regions(&self.pyramid.root.join("region"))
            .into_iter()
            .filter(|&(rx, rz, changed)| {
                now.duration_since(changed).is_ok_and(|age| age >= SETTLE)
                    && modified(&self.pyramid.path((0, rx, rz))).is_none_or(|page| page < changed)
            })
            .map(|(rx, rz, _)| (rx, rz))
            .collect();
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

fn encode(cells: &[Option<Column>], level: u32, key: [u32; 2]) -> Vec<u8> {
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
