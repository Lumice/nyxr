"""Linux: python3 tests/chat_speed.py BEFORE AFTER, both built with the same profile.

Use the large mock server from speed.py. Load the whole text channel, then
draw the same 1080p view in batches of 100 frames. Skip the warm-up batch.
"""
import contextlib
import io
import pathlib
import re
import statistics
import sys
import tempfile

import speed
import tour


def measure(path, binary):
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        _, bad, _ = tour.run(path, binary, None, True, ["--speed"])
    log = out.getvalue().partition("\n\n")[0]
    if bad:
        sys.exit("\n".join(bad))
    if "log where channel: bench-000" not in log or not re.search(r"^log long: 300 messages, scroll [1-9]", log, re.M):
        sys.exit("The text channel did not load completely.")
    times = re.findall(r"^full repaint: ([\d.]+) ms \(([\d.]+) ms CPU\)", log, re.M)
    if len(times) != 4:
        sys.exit("Missing repaint measurements.")
    return [(float(wall), float(cpu)) for wall, cpu in times[1:]]


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    binaries = [pathlib.Path(arg).resolve() for arg in sys.argv[1:]]
    totals = [[], []]
    with tempfile.TemporaryDirectory() as d:
        path = pathlib.Path(d, "chat-speed.txt")
        path.write_text("first 1920 1080\npress Login\nwait 700\n" + speed.channel(0)
                        + "wait 1000\nmove 600 400\n" + "wheel 12000\nwait 500\n" * 6
                        + "log long\nwheel -3000\nwait 350\n" + "speed\n" * 4 + "check measured\n")
        for i in [0, 1, 1, 0, 0, 1]:
            times = measure(path, binaries[i])
            totals[i].extend(times)
            print(binaries[i].name, "(wall, CPU) ms", times, flush=True)
    for binary, times in zip(binaries, totals):
        wall, cpu = map(statistics.median, zip(*times))
        print(f"{binary.name} median per frame: {wall:.3f} ms ({cpu:.3f} ms CPU)")


if __name__ == "__main__":
    main()
