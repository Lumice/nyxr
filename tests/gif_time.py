"""Measure the longest event and paint on the UI thread during GIF playback."""
import contextlib
import io
import pathlib
import re
import sys
import tempfile

import speed
import tour


def main():
    binary = pathlib.Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else tour.HERE.parent / "target/release/nyxr"
    with tempfile.TemporaryDirectory() as d:
        path = pathlib.Path(d, "large-gifs.txt")
        path.write_text("size 1440 1080\npress Login\n" + speed.channel(21) + """until-playing 3
wait 500
playing large
mem active
playback 5000
check active
hidden 1
wait 500
mem hidden
playback 1000
""")
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            _, bad, _ = tour.run(path, binary, None, True, ["--speed"])
        log = out.getvalue().partition("\n\n")[0]
        if "log playing large: 3" not in log or "log where channel: bench-021" not in log:
            bad.append("expected three large GIFs")
        advances = re.findall(r"^playback: (\d+) advances", log, re.M)
        if len(advances) != 2 or int(advances[0]) < 3 or int(advances[1]):
            bad.append("expected playback only while visible")
        print(log.strip())
        if bad:
            sys.exit("\n".join(bad))


if __name__ == "__main__":
    main()
