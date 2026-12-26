"""Linux: run python3 tests/speed.py [binary] after cargo build --release.

Each input test is the mean of 100 inputs with a repaint after each one.
Scroll is measured far back in the channel and again at the newest message.
Full repaints are at 1080p, 4K, then 1080p with moving pictures. Memory is
measured after trimming. Private memory is Private_Clean + Private_Dirty.
"""
import contextlib
import io
import pathlib
import re
import sys
import tempfile


def setup(m):
    """The member list is paged, just as on a normal server."""
    g = m.G0
    missing = 5000 - sum("member" in row for row in m.LIST)
    more = [m.listed(m.user(10000 + i, f"Visitor {i}", False), "offline") for i in range(missing)]
    next(row["group"] for row in m.LIST if row.get("group", {}).get("id") == "offline")["count"] += missing
    m.LIST.extend(more)
    for i in range(500 - len(g["channels"])):
        c = m.channel(g["id"], f"bench-{i:03}", pos=i + 10)
        g["channels"].append(c)
        cid = c["id"]
        lines = []
        for j in range(300 if i < 2 else 50 if i < 21 else 3 if i == 21 else 0):
            who = m.USERS[1 + j % 7]
            if i == 21:
                pic = m.pic(f"speed-large-{j}.gif", 960, 540, "image/gif", 32)
                file = dict(pic, id=m.snow(), filename="large.gif", size=500000)
                line = m.message(cid, who, "", 5000 - j * 10, attachments=[file])
            elif i != 1:
                line = m.message(cid, who, m.say(), 5000 - j * 10)
            elif j % 2:
                sticker = dict(g["stickers"][0], id=str(20000 + j))
                line = m.message(cid, who, "", 5000 - j * 10, stickers=[sticker])
            else:
                pic = m.pic(f"speed-{j}.gif", 240, 136, "image/gif", 32)
                file = dict(pic, id=m.snow(), filename="picture.gif", size=50000)
                line = m.message(cid, who, "", 5000 - j * 10, attachments=[file])
            lines.append(line)
        if lines:
            m.MSGS[cid] = lines
            c["last_message_id"] = lines[-1]["id"]
            m.READ[cid] = {"id": cid, "last_message_id": lines[-1]["id"], "mention_count": 0}


def channel(i):
    return f"key ctrl+k\ntype bench-{i:03}\nkey enter\nwhere channel\n"


def script():
    return ("first 1920 1080\npress Login\nwait 700\nmem idle\ncpu start\nwait 940\ncpu idle\n"
            + channel(0) + """wait 900
mem large
move 600 400
wheel 12000
wait 300
wheel 12000
wait 300
wheel 12000
wait 300
log long
wheel -3000
speed scroll
wheel -50000
wait 300
speed
speed scroll
check scroll
speed hover
check hover
speed type
check type
key ctrl+back
size 3840 2160
wait 400
speed
size 1920 1080
wait 300
type !burst
cpu start
key enter
drag-text Relay update number 500
cpu burst
log burst
""" + "".join(channel(i) for i in range(2, 21)) + "wait 500\nmem twenty\n" + channel(1) + """until-playing 4
wait 900
playing before
mem moving
playback 2000
speed
move 600 400
wheel 2400
until-playing 4
wheel 2400
until-playing 4
wheel 2400
until-playing 4
wheel 2400
until-playing 4
wait 1200
playing after
mem scrolled
playback 2000
check moving
""")


def main():
    import tour
    binary = pathlib.Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else tour.HERE.parent / "target/release/nyxr"
    with tempfile.TemporaryDirectory() as d:
        path = pathlib.Path(d, "speed.txt")
        path.write_text(script())
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            _, bad, _ = tour.run(path, binary, None, True, ["--speed"])
        # Verbose tours repeat log lines in the request list after stdout.
        log = out.getvalue().partition("\n\n")[0]
        channels = re.findall(r"^log where channel: (.*)", log, re.M)
        if channels != [f"bench-{i:03}" for i in [0, *range(2, 21), 1]]:
            bad.append("did not open twenty text channels and one with animations")
        if not re.search(r"^log long: [23]\d\d messages, scroll [1-9]", log, re.M):
            bad.append("did not scroll through 200 messages")
        for label in ("before", "after"):
            if not re.search(rf"^log playing {label}: ([4-9]|[1-9]\d+)$", log, re.M):
                bad.append(f"too few animations {label} scrolling")
        for line in log.splitlines():
            if line.startswith(("first paint:", "mem ", "cpu ", "playback:", "log long:", "log burst:", "log playing ",
                                "full repaint:", "scroll:", "hover:", "type:", "check ")):
                print(line)
        if bad:
            sys.exit("\n".join(bad))


if __name__ == "__main__":
    main()
