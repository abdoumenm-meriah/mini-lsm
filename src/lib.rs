//! One writer, sorted UTF-8 keys and a synchronous log. Linux filesystem semantics.
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

type Row = (String, Option<String>);
type Result<T> = io::Result<T>;
const BLOCK: usize = 32;
const MAX_ROW: usize = 1024 * 1024;
fn corrupt() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid record")
}

#[derive(Clone, Serialize, Deserialize)]
struct Index {
    first: String,
    offset: u64,
    len: u64,
    crc: u32,
}
#[derive(Clone, Serialize, Deserialize)]
struct Table {
    id: u64,
    blocks: Vec<Index>,
    bloom: Vec<u8>,
    bytes: u64,
}
#[derive(Default, Serialize, Deserialize, Clone)]
struct Manifest {
    next: u64,
    tables: Vec<Table>,
}
#[derive(Default, Clone, Copy)]
pub struct Counters {
    pub written: u64,
    pub logical: u64,
    pub gets: u64,
    pub reads: u64,
    pub cache_hits: u64,
}

pub struct Db {
    dir: PathBuf,
    _lock: File,
    wal: File,
    mem: BTreeMap<String, Option<String>>,
    manifest: Manifest,
    limit: usize,
    cache: VecDeque<((u64, u64), Vec<Row>)>,
    pub stats: Counters,
    poisoned: bool,
}

fn bits(key: &str, bytes: usize) -> impl Iterator<Item = usize> {
    let h = crc32fast::hash(key.as_bytes());
    let stride = h.rotate_left(15) | 1;
    (0u32..6).map(move |i| h.wrapping_add(i.wrapping_mul(stride)) as usize % (8 * bytes))
}
fn table_path(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id}.sst"))
}
fn sync_dir(dir: &Path) -> Result<()> {
    File::open(dir)?.sync_all()
}

impl Db {
    pub fn open(path: impl AsRef<Path>, limit: usize) -> Result<Self> {
        let dir = path.as_ref().to_owned();
        fs::create_dir_all(&dir)?;
        let lock = File::create(dir.join("LOCK"))?;
        lock.try_lock_exclusive()?;
        let manifest: Manifest = match fs::read(dir.join("MANIFEST")) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Manifest::default(),
            Err(e) => return Err(e),
        };
        for t in &manifest.tables {
            if fs::metadata(table_path(&dir, t.id))?.len() != t.bytes
                || t.blocks.is_empty()
                || t.bloom.is_empty()
            {
                return Err(corrupt());
            }
        }
        let mut wal = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(dir.join("wal"))?;
        sync_dir(&dir)?;
        let mut raw = vec![];
        wal.read_to_end(&mut raw)?;
        let mut pos = 0;
        let mut mem = BTreeMap::new();
        while pos + 8 <= raw.len() {
            let len = u32::from_le_bytes(raw[pos..pos + 4].try_into().unwrap()) as usize;
            if len > MAX_ROW {
                return Err(corrupt());
            }
            if pos + 8 + len > raw.len() {
                break;
            }
            let body = &raw[pos + 8..pos + 8 + len];
            if crc32fast::hash(body).to_le_bytes() != raw[pos + 4..pos + 8] {
                return Err(corrupt());
            }
            let (key, value): Row = serde_json::from_slice(body)?;
            mem.insert(key, value);
            pos += 8 + len;
        }
        wal.set_len(pos as u64)?;
        wal.sync_all()?;
        Ok(Self {
            dir,
            _lock: lock,
            wal,
            mem,
            manifest,
            limit: limit.max(1),
            cache: VecDeque::new(),
            stats: Counters::default(),
            poisoned: false,
        })
    }

    pub fn write(&mut self, key: String, value: Option<String>) -> Result<()> {
        if self.poisoned {
            return Err(io::Error::other("reopen after IO failure"));
        }
        let body = serde_json::to_vec(&(&key, &value))?;
        if body.len() > MAX_ROW {
            return Err(corrupt());
        }
        self.poisoned = true;
        self.wal.write_all(&(body.len() as u32).to_le_bytes())?;
        self.wal.write_all(&crc32fast::hash(&body).to_le_bytes())?;
        self.wal.write_all(&body)?;
        self.wal.sync_all()?;
        self.stats.written += 8 + body.len() as u64;
        self.stats.logical += (key.len() + value.as_ref().map_or(0, String::len)) as u64;
        self.mem.insert(key, value);
        if self.mem.len() >= self.limit || self.wal.metadata()?.len() > 8 * 1024 * 1024 {
            self.flush_inner()?
        }
        self.poisoned = false;
        Ok(())
    }

    fn block(&mut self, id: u64, b: &Index) -> Result<Vec<Row>> {
        let tag = (id, b.offset);
        if let Some(i) = self.cache.iter().position(|(t, _)| *t == tag) {
            self.stats.cache_hits += 1;
            let item = self.cache.remove(i).unwrap();
            self.cache.push_back(item);
            return Ok(self.cache.back().unwrap().1.clone());
        }
        let mut f = File::open(table_path(&self.dir, id))?;
        f.seek(SeekFrom::Start(b.offset))?;
        let mut buf = vec![0; b.len as usize];
        f.read_exact(&mut buf)?;
        if crc32fast::hash(&buf) != b.crc {
            return Err(corrupt());
        }
        let rows: Vec<Row> = serde_json::from_slice(&buf)?;
        self.stats.reads += 1;
        if self.cache.len() == 64 {
            self.cache.pop_front();
        }
        self.cache.push_back((tag, rows.clone()));
        Ok(rows)
    }

    pub fn get(&mut self, key: &str) -> Result<Option<String>> {
        self.stats.gets += 1;
        if let Some(v) = self.mem.get(key) {
            return Ok(v.clone());
        }
        for i in (0..self.manifest.tables.len()).rev() {
            let t = &self.manifest.tables[i];
            if !bits(key, t.bloom.len()).all(|i| t.bloom[i / 8] & (1 << (i % 8)) != 0) {
                continue;
            }
            let j = t.blocks.partition_point(|b| b.first.as_str() <= key);
            if j == 0 {
                continue;
            }
            let id = t.id;
            let index = t.blocks[j - 1].clone();
            let rows = self.block(id, &index)?;
            if let Ok(p) = rows.binary_search_by(|r| r.0.as_str().cmp(key)) {
                return Ok(rows[p].1.clone());
            }
        }
        Ok(None)
    }

    fn rows(&mut self, t: &Table, lo: &str, hi: Option<&str>) -> Result<Vec<Row>> {
        let start = t
            .blocks
            .partition_point(|b| b.first.as_str() <= lo)
            .saturating_sub(1);
        let mut rows = Vec::new();
        for b in &t.blocks[start..] {
            if hi.is_some_and(|h| b.first.as_str() >= h) {
                break;
            }
            rows.extend(
                self.block(t.id, b)?
                    .into_iter()
                    .filter(|(k, _)| k.as_str() >= lo && hi.is_none_or(|h| k.as_str() < h)),
            );
        }
        Ok(rows)
    }

    pub fn scan(&mut self, lo: &str, hi: &str) -> Result<Vec<(String, String)>> {
        if hi <= lo {
            return Ok(Vec::new());
        }
        let mut sources = vec![];
        for t in &self.manifest.tables.clone() {
            sources.push(self.rows(t, lo, Some(hi))?)
        }
        sources.push(
            self.mem
                .range(lo.to_owned()..hi.to_owned())
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        );
        Ok(merge(sources)
            .filter_map(|(k, v)| v.map(|x| (k, x)))
            .collect())
    }

    // Install immutable bytes first. MANIFEST is the only publication point.
    fn replace(&mut self, range: std::ops::Range<usize>, rows: Vec<Row>) -> Result<()> {
        let mut next = self.manifest.clone();
        let id = next.next;
        next.next += 1;
        let mut f = File::create(table_path(&self.dir, id))?;
        let mut t = Table {
            id,
            bytes: 0,
            bloom: vec![0; (rows.len() * 10).div_ceil(8).max(8)],
            blocks: vec![],
        };
        for chunk in rows.chunks(BLOCK) {
            for (key, _) in chunk {
                for i in bits(key, t.bloom.len()) {
                    t.bloom[i / 8] |= 1 << (i % 8)
                }
            }
            let data = serde_json::to_vec(chunk)?;
            t.blocks.push(Index {
                first: chunk[0].0.clone(),
                offset: t.bytes,
                len: data.len() as u64,
                crc: crc32fast::hash(&data),
            });
            f.write_all(&data)?;
            t.bytes += data.len() as u64;
        }
        f.sync_all()?;
        sync_dir(&self.dir)?;
        self.stats.written += t.bytes;
        let obsolete: Vec<_> = next.tables.splice(range, [t]).collect();
        let temp = self.dir.join("MANIFEST.new");
        let bytes = serde_json::to_vec(&next)?;
        let mut file = File::create(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        self.stats.written += bytes.len() as u64;
        fs::rename(temp, self.dir.join("MANIFEST"))?;
        sync_dir(&self.dir)?;
        self.manifest = next;
        for old in obsolete {
            fs::remove_file(table_path(&self.dir, old.id))?
        }
        Ok(())
    }

    pub fn flush(&mut self) -> Result<()> {
        if self.poisoned {
            return Err(io::Error::other("reopen after IO failure"));
        }
        self.poisoned = true;
        self.flush_inner()?;
        self.poisoned = false;
        Ok(())
    }
    fn flush_inner(&mut self) -> Result<()> {
        if self.mem.is_empty() {
            return Ok(());
        }
        let n = self.manifest.tables.len();
        self.replace(
            n..n,
            self.mem
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        )?;
        self.wal.set_len(0)?;
        self.wal.sync_all()?;
        self.mem.clear();
        // Keep temporal order. Never merge across an intervening generation.
        while let Some(i) = self.manifest.tables.windows(4).position(|w| {
            let min = w.iter().map(|t| t.bytes).min().unwrap();
            w.iter().all(|t| t.bytes <= min * 2)
        }) {
            let user_counts = (self.stats.reads, self.stats.cache_hits);
            let mut sources = vec![];
            for t in &self.manifest.tables[i..i + 4].to_vec() {
                sources.push(self.rows(t, "", None)?)
            }
            (self.stats.reads, self.stats.cache_hits) = user_counts;
            self.replace(i..i + 4, merge(sources).collect())?;
        }
        Ok(())
    }
}

// One heap entry per run. Larger generation wins ties.
fn merge(runs: Vec<Vec<Row>>) -> impl Iterator<Item = Row> {
    let mut iters: Vec<_> = runs.into_iter().map(Vec::into_iter).collect();
    let mut heap = BinaryHeap::new();
    for (i, it) in iters.iter_mut().enumerate() {
        if let Some((k, v)) = it.next() {
            heap.push((Reverse(k), i, v))
        }
    }
    let mut previous: Option<String> = None;
    std::iter::from_fn(move || loop {
        let (Reverse(key), i, value) = heap.pop()?;
        if let Some((k, v)) = iters[i].next() {
            heap.push((Reverse(k), i, v))
        }
        if previous.as_ref() != Some(&key) {
            previous = Some(key.clone());
            return Some((key, value));
        }
    })
}

