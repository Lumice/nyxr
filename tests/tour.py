#!/usr/bin/env python3
"""Walks the real client through a fake Fluxer without opening a window.

Usage: tour.py [--bin target/debug/nyxr] [--only NAME] [--out DIR]
Every file in tests/tours runs at the same time, each with its own server and
settings. A tour fails if the client crashes, a partial repaint differs from a
full one, a request is wrong or missing, or the session reaches the media host.
`--only screens --out docs` makes the pictures in the README.
"""
import argparse, concurrent.futures, json, os, pathlib, re, socket, subprocess, sys, tempfile, time, urllib.request

HERE = pathlib.Path(__file__).resolve().parent
# Requests each tour has to make: a pattern for "METHOD path body".
EXPECT = {
    "admin": [r'DELETE /guilds/\d+/members/1004/roles/8000 ', r'PUT /guilds/\d+/members/1004/roles/8001 ', r'POST /guilds/\d+/roles .*"Night watch"', r'PATCH /guilds/\d+/roles/80\d+ .*"mentionable": true',
              r'PATCH /guilds/\d+/roles/80\d+ .*"color": 16746496', r'POST /guilds/\d+/channels .*"field-notes", "type": 0', r'DELETE /channels/\d+ ',
              r'copied "https://fluxer\.example/relay0"', r'DELETE /invites/relay0', r'PATCH /guilds/\d+/members/1003 .*"communication_disabled_until": "20',
              r'PUT /guilds/\d+/bans/1004', r'DELETE /guilds/\d+/bans/1004', r'PUT /channels/\d+/pins/\d+'],
    "me": [r'copied "1003"', r'PATCH /users/@me .*"accent_color": 16746496, "bio": "First line\\nand \*a second\* one with <:nod:5004>", "global_name": "Nyx", "pronouns": "they/them"',
           r'PATCH /users/@me .*"avatar": "data:image/png', r'PATCH /users/@me .*"banner": null', r'PATCH /users/@me/settings .*"status": "dnd"', r'WS 3 .*"status": "dnd"',
           r'PATCH /users/@me/settings .*"text": "on the roof"', r'PATCH /users/@me/settings .*"expires_at": "20', r'WS 3 .*"on the roof"',
           r'PATCH /users/@me/settings .*"friend_source_flags": 0', r'PATCH /users/@me/settings .*"restricted_guilds": \["\d+"\]', r'POST .*allowed here'],
    "reading": [r'copied "That light! :nod: Which trail is this\?"'],
    "finding": [r'log down: 2\d\d messages, scroll 0, ', r'POST /search/messages .*"author_id": \["1001"\].*"content": "the"', r'"page": 2',
                r'WS 14 .*"member_list_channels": \{"\d+": \[\[0, 99\], \[100, 199\]\]', r'WS 14 .*"member_list_channels": \{"\d+": \[\]\}'],
    "writing": [r'POST /channels/\d+/messages .*hello \*\*there\*\* .*<@1001>', r'PATCH /channels/\d+/messages/\d+ .*to be edited now',
                r'(PUT|DELETE) /channels/\d+/messages/\d+/reactions/', r'POST .*note\.txt', r'POST .*klipy\.com/gifs/', r'POST .*back again'],
    "panels": [r'POST /users/@me/channels .*1004', r'POST /channels/\d+/messages .*hello Okonkwo',
               r'PATCH /users/@me/guilds/\d+/settings '],
}


# Requests no tour may make.
NEVER = [r"nothing of this may be sent", r'"accent_color": 0,']


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def run(tour, binary, out):
    port, bad = free_port(), []
    base = f"http://127.0.0.1:{port}"
    with tempfile.TemporaryDirectory() as d:
        conf = pathlib.Path(d, "nyxr")
        conf.mkdir()
        (conf / "config.toml").write_text(f'instance = "{base}"\n')
        env = {**os.environ, "XDG_CONFIG_HOME": d, "XDG_CACHE_HOME": d + "/cache"}
        server = subprocess.Popen([sys.executable, HERE / "mock_server.py", "--port", str(port)], stdout=subprocess.PIPE, text=True)
        try:
            server.stdout.readline()
            time.sleep(.2)
            p = subprocess.run([binary, "--script", tour], env=env, cwd=out or d, capture_output=True, text=True, timeout=90)
            log = json.load(urllib.request.urlopen(base + "/log"))
        except subprocess.TimeoutExpired:
            return tour.stem, ["took longer than 90 seconds"]
        finally:
            server.kill()
    if p.returncode:
        bad.append(f"exit {p.returncode}: {p.stderr.strip()[-600:]}")
    bad += [x for x in p.stderr.splitlines() if "skipped an event" in x]
    checks = re.findall(r"check (.*): (\d+) stale pixels", p.stdout)
    if len(checks) != len(re.findall("^check ", tour.read_text(), re.M)):
        bad.append(f"only {len(checks)} checks ran")
    bad += [f"{name}: {n} stale pixels" for name, n in checks if n != "0"]
    bad += [x for x in log if isinstance(x, str)]
    sent = [f"{x[0]} {x[1]} {json.dumps(x[2])}" for x in log if isinstance(x, list)]
    sent += re.findall("^(?:copied|log) .*", p.stdout, re.M)
    bad += [f"no request like {e}" for e in EXPECT.get(tour.stem, []) if not any(re.search(e, s) for s in sent)]
    bad += [f"must not be sent: {s}" for s in sent if any(re.search(n, s) for n in NEVER)]
    if opt.verbose:
        print(p.stdout, p.stderr, *sent, sep='\n')
    return tour.stem, bad


ap = argparse.ArgumentParser()
ap.add_argument("--bin", default=HERE.parent / "target/debug/nyxr")
ap.add_argument("--only")
ap.add_argument("--verbose", action="store_true", help="show what the client said and asked for")
ap.add_argument("--out", type=pathlib.Path)
opt = ap.parse_args()
tours = [t for t in sorted((HERE / "tours").glob("*.txt")) if opt.only in (None, t.stem)]
if not tours:
    sys.exit("no such tour")
with concurrent.futures.ThreadPoolExecutor() as pool:
    results = list(pool.map(lambda t: run(t, pathlib.Path(opt.bin).resolve(), opt.out and opt.out.resolve()), tours))
for name, bad in results:
    print(f"{'FAIL' if bad else 'ok  '} {name}")
    for b in bad:
        print("     " + b)
sys.exit(any(bad for _, bad in results))
