"""Kill an active subprocess. Keep unique keys so pending writes cannot mask loss."""

import json
import random
import subprocess
import tempfile
import threading


def start(d):
    return subprocess.Popen(
        ["target/release/store", d, "8"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
    )


def ask(p, line):
    p.stdin.write(line + "\n")
    p.stdin.flush()
    reply = p.stdout.readline()
    if not reply:
        raise BrokenPipeError()
    return json.loads(reply.split(" ", 1)[1])


def crash(seed):
    rng = random.Random(seed)
    acknowledged = {}
    with tempfile.TemporaryDirectory() as d:
        for epoch in range(10):
            p = start(d)
            try:
                for k, v in acknowledged.items():
                    assert ask(p, "GET " + k) == v, (seed, k)
                timer = threading.Timer(rng.uniform(0.005, 0.04), p.kill)
                timer.start()
                i = 0
                try:
                    while True:
                        k = f"{epoch}-{i}"
                        ask(p, f"PUT {k} value-{k}")
                        acknowledged[k] = "value-" + k
                        i += 1
                except BrokenPipeError:
                    pass
                timer.join()
                assert p.wait() == -9
            finally:
                p.kill()
                p.wait()
        assert acknowledged
        with start(d) as p:
            for k, v in acknowledged.items():
                assert ask(p, "GET " + k) == v
            p.stdin.close()
        print(seed, len(acknowledged), "acknowledged keys verified")


if __name__ == "__main__":
    for seed in range(3):
        crash(seed)
