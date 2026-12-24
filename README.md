# mini-lsm

A single-writer storage engine in Rust. It keeps recent keys in a sorted map, writes each change to a log and merges sorted files when four adjacent files have similar sizes. The interesting case is a crash between publishing a file and clearing the log.

## Quickstart

Use Linux with a recent stable Rust toolchain, Cargo and Python 3.11+. Run these in the repository.

```bash
cargo test --locked
cargo build --release --locked
printf 'PUT city Oran\nFLUSH\nGET city\n' | target/release/store data/demo
```

The last line ends in "Oran". The first number on each line is time in nanoseconds. Read it again with `echo 'GET city' | target/release/store data/demo`. The library also exposes scan(lo, hi) with an exclusive upper bound. The CLI accepts single-token keys, string values, GET, PUT, DEL, FLUSH, STATS and RESET for counters.

```mermaid
flowchart LR
  Write --> WAL --> Memtable --> Flush --> Tables
  Tables --> Compaction --> Tables
  Read --> Memtable
  Read --> Bloom --> Index --> Cache --> Tables
  Tables --> Merge
  Memtable --> Merge
```

## On-disk format

```text
wal        [u32 LE length][u32 LE CRC32][JSON key and value] repeated
N.sst      [sorted JSON array of 32 rows][next block][short tail]
MANIFEST   JSON next id, oldest to newest files
           per file     id | byte length | Bloom bytes | block index
           per block    first key | offset | length | CRC32
LOCK       advisory exclusive writer lock
```

A JSON null is a tombstone. A completed write has passed sync_all. Flush syncs the table and parent directory before replacing the manifest, then truncates the WAL. Replaying a duplicate suffix is safe because writes assign values or tombstones. A short last frame is discarded. A complete row with a bad checksum stops recovery.

## Test and compare

Use a fresh virtual environment for Plyvel. These commands install LevelDB headers on Ubuntu and compare the same seeded operations on fresh databases.

```bash
python3 tests/crash.py
sudo apt-get install -y libleveldb-dev python3-venv python3-dev g++
python3 -m venv .venv
.venv/bin/python -m pip install plyvel
.venv/bin/python compare.py --keys 4096 --count 20000 --seed 42
```

The crash test sends SIGKILL while writing and checks every acknowledged unique key after reopening. It cannot simulate a power cut. Repeat the comparison with different seeds and record filesystem, drive, CPU, compiler, LevelDB version and sample counts.

## Results

| Reads | mini p99 µs | LevelDB p99 µs | mini bytes written / logical bytes | mini block reads / GET |
|---|---|---|---|---|
| 95% | TBD | TBD | TBD | TBD |
| 50% | TBD | TBD | TBD | TBD |
| 5% | TBD | TBD | TBD | TBD |

The uniform read/update mixes borrow the workload idea from [YCSB](https://github.com/brianfrankcooper/YCSB). The harness checks every returned value against [LevelDB](https://github.com/google/leveldb). Both engines sync writes and run without compression. Rust timings exclude IPC, while LevelDB timings include the Python binding. The harness interleaves operations, so cache and background work can interfere. The reference reports latency only. Mini counts WAL, SST and manifest payload bytes, excluding filesystem metadata. Reads count data-block cache misses and exclude compaction. These counters do not measure physical device traffic.

## Tradeoffs and limitations

Size-tiered compaction can rewrite fewer bytes than leveling, but has more overlapping runs. Four adjacent tables within a factor of two merge in place. Keeping them adjacent preserves overwrite order, although uneven sizes can delay compaction indefinitely. Bloom false positives cost an index lookup and possibly a block read. The 64-block LRU cache holds decoded rows.

Scans use a heap merge after loading matching blocks into memory. Compaction also materializes its inputs. Tombstones remain, orphan files may survive a crash, and the manifest assumes intact metadata. Reopen after any I/O error. Linux directory sync and rename behavior are required. The implementation borrows the design from the [original LSM paper](https://dsf.berkeley.edu/cs286/papers/lsm-acta1996.pdf).

See [design notes and review questions](docs/review.md). Code is available under the [MIT license](LICENSE).

## Scholarship acknowledgment

My master’s studies in Computer Science at Université Sorbonne Paris Nord are supported by an excellence scholarship from the [EUR Paris Nord Graduate School in Mathematics and Computer Science](https://eur.univ-paris13.fr/) (PNGS-M&CS). The French government supports the programme under [ANR-18-EURE-0024](https://anr.fr/ProjetIA-18-EURE-0024).
