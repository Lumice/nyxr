"""Linux: compare two releases built with the first-paint CPU counter.

Run python3 tests/paint_time.py OLD NEW --core 2. Only the client is pinned.
Each pair starts fresh. The full repaint time is the mean over 100 frames.
"""
import argparse
import contextlib
import io
import os
import pathlib
import re
import shlex
import statistics
import tempfile

import speed
import tour


def measure(binary, core, folder):
    launcher = folder / "client"
    launcher.write_text(f'#!/bin/sh\nexec taskset -c {core} {shlex.quote(str(binary.resolve()))} "$@"\n')
    launcher.chmod(0o700)
    path = folder / "paint.txt"
    path.write_text("first 1920 1080\npress Login\nwait 700\n" + speed.channel(0)
                    + "wait 900\nsize 3840 2160\nwait 400\nlog loaded\nspeed\ncheck large\n")
    output = io.StringIO()
    with contextlib.redirect_stdout(output):
        _, bad, _ = tour.run(path, launcher, None, True, ["--speed"])
    log = output.getvalue().partition("\n\n")[0]
    if "log where channel: bench-000" not in log or not re.search(r"log loaded: [1-9]\d+ messages", log):
        bad.append("missing chat")
    values = re.findall(r"^(?:first paint|full repaint): .*?\(([\d.]+) ms CPU\)", log, re.M)
    if bad or len(values) != 2:
        raise SystemExit("\n".join([*bad, "Expected CPU readings for first paint and full repaint.", log]))
    return tuple(map(float, values))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("old", type=pathlib.Path)
    parser.add_argument("new", type=pathlib.Path)
    parser.add_argument("--core", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--pairs", type=int, default=10)
    args = parser.parse_args()
    if args.pairs < 1 or args.core not in os.sched_getaffinity(0):
        parser.error("Choose at least one pair and an available CPU.")
    print(f"CPU {args.core}, milliseconds of process CPU time per paint")
    results = {"old": [], "new": []}
    with tempfile.TemporaryDirectory() as folder:
        for i in range(args.pairs):
            for name, binary in (("old", args.old), ("new", args.new)):
                first, full = measure(binary, args.core, pathlib.Path(folder))
                results[name].append((first, full))
                print(f"{i + 1} {name} first {first:.3f} 4K {full:.3f}", flush=True)
    for name, pairs in results.items():
        for label, series in zip(("first", "4K"), zip(*pairs)):
            print(f"{name} {label} min {min(series):.3f} median {statistics.median(series):.3f}")


if __name__ == "__main__":
    main()
