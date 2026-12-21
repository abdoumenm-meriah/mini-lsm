"""Matched uniform workloads with durable single-key writes on both sides."""

import argparse
import json
import random
import subprocess
import tempfile
from time import perf_counter_ns
from pathlib import Path
import plyvel


def compare(read_pct, count, keys, seed):
    rng = random.Random(seed)
    initial = [("PUT", f"k{i:07}", f"{i:064}") for i in range(keys)]
    trace = [
        (
            "GET" if rng.randrange(100) < read_pct else "PUT",
            f"k{rng.randrange(keys):07}",
            f"{rng.getrandbits(256):064x}",
        )
        for _ in range(count)
    ]
    with tempfile.TemporaryDirectory() as d:
        p = subprocess.Popen(
            ["target/release/store", d + "/mini"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
        )
        other = plyvel.DB(d + "/ref", create_if_missing=True, compression=None)

        def command(line):
            p.stdin.write(line + "\n")
            p.stdin.flush()
            return p.stdout.readline().strip()

        lat = {"mini": [], "leveldb": []}
        try:
            for seq in [initial, trace]:
                for op, k, v in seq:
                    ns, raw = command(
                        f"{op} {k} {v}" if op == "PUT" else f"GET {k}"
                    ).split(" ", 1)
                    key = k.encode()
                    value = v.encode()
                    start = perf_counter_ns()
                    if op == "GET":
                        result = other.get(key)
                    else:
                        other.put(key, value, sync=True)
                    dt = perf_counter_ns() - start
                    if op == "GET" and result.decode() != json.loads(raw):
                        raise RuntimeError("read mismatch")
                    if seq is trace:
                        lat["mini"].append(int(ns))
                        lat["leveldb"].append(dt)
                if seq is initial:
                    command("FLUSH")
                    command("RESET")
            written, logical, gets, reads, hits = map(int, command("STATS").split())
            return dict(
                seed=seed,
                read_percent=read_pct,
                operations=count,
                keys=keys,
                p99_us={
                    k: sorted(t)[(99 * len(t) - 1) // 100] / 1000
                    for k, t in lat.items()
                },
                write_amp=written / logical if logical else None,
                blocks_per_get=reads / gets if gets else None,
                cache_hits=hits,
            )
        finally:
            p.stdin.close()
            p.wait()
            other.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--count", type=int, default=20000)
    parser.add_argument("--keys", type=int, default=4096)
    parser.add_argument("--seed", type=int, default=42)
    args = parser.parse_args()
    Path("results").mkdir(exist_ok=True)
    records = [compare(p, args.count, args.keys, args.seed) for p in (95, 50, 5)]
    out = json.dumps(records, indent=2)
    Path(f"results/run-{args.seed}.json").write_text(out)
    print(out)
