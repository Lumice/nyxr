#!/usr/bin/env python3
"""A small fake Fluxer for testing the client without an account.

Usage: mock_server.py [--port 8471] [--guilds 4]
Serves discovery, the REST routes the client uses, pictures and the gateway on
one port. Everything lives in memory. Needs Pillow for the pictures.
Messages with special text trigger things: "!drop" closes the gateway,
"!ping" makes someone mention you, "!fail" is rejected.
"""
import argparse, base64, colorsys, functools, hashlib, io, json, math, random, re, socketserver, struct, sys, threading, time
from http.server import BaseHTTPRequestHandler
from urllib.parse import parse_qs, unquote, urlparse
from PIL import Image, ImageDraw

ap = argparse.ArgumentParser()
ap.add_argument("--port", type=int, default=8471)
ap.add_argument("--guilds", type=int, default=4)
opt = ap.parse_args()
BASE = f"http://127.0.0.1:{opt.port}"
rnd = random.Random(4)
lock = threading.RLock()
EPOCH = 1420070400000
_n = 0


def snow(ago=0.0):
    global _n
    _n += 1
    return str((int((time.time() - ago) * 1000) - EPOCH) << 22 | _n % 4096)


def user(i, name, avatar=True):
    return {"id": str(1000 + i), "username": name.lower(), "global_name": name, "avatar": f"a{i}" if avatar else None, "bot": False, "discriminator": f"{i % 10000:04}"}


NAMES = ["You", "Mira", "Theo", "Juniper", "Okonkwo", "Sasha", "Beatriz", "Kaito"]
USERS = [user(i, n, i % 3 != 2) for i, n in enumerate(NAMES)]
USERS[4]["bot"] = True
ME = USERS[0]
MINE = {"bio": "Night shift at the relay.", "pronouns": None, "accent_color": 0x9cbfae, "banner": None}
GUILDS, DMS, MSGS, READ = [], [], {}, {}


def channel(gid, name, kind=0, parent=None, pos=0, topic=None):
    c = {"id": snow(9e6), "type": kind, "guild_id": gid, "name": name, "position": pos, "parent_id": parent, "topic": topic}
    c["last_message_id"] = None
    return c


def message(cid, author, content, ago=0.0, **kw):
    m = {"id": snow(ago), "channel_id": cid, "author": author, "type": 0, "content": content, "flags": 0,
         "edited_timestamp": None, "mention_everyone": False, "mentions": [], "embeds": [], "attachments": [],
         "stickers": [], "reactions": [], "nonce": None}
    m.update(kw)
    return m


def pic(name, w, h, kind="image/png", flags=0):
    u = f"{BASE}/files/{name}?w0={w}&h0={h}"
    return {"url": u, "proxy_url": u, "width": w, "height": h, "content_type": kind, "flags": flags}


LINES = """
The signal drops again near the bridge.
I moved the relay up two floors and it holds now.
Which is odd, because nothing else changed apart from the cable and the weather. We should log it for a week before calling it fixed.
Agreed.
Can someone check the east antenna when they're up there?
On it.
Same here, but only after midnight.
Coffee first.
The new battery got through the whole night with 41% left, so we can probably drop the second one and save the weight.
Nice!
I'll write it up tomorrow.
Does anyone still have the old wiring diagram?
Found it, it was in the drawer with the fuses.
Wind is picking up, so I tied the mast down twice.
That explains the noise.
Reading 12.6 volts at the far end, which is better than I expected from that length of wire.
Let's keep it that way.
Rain until Thursday, then clear skies.
Good time to repaint the box.
I have half a tin of green left.
Green it is.
""".strip().splitlines()
_line = 0


def say():
    global _line
    _line += 1
    return LINES[_line % len(LINES)]


for g in range(opt.guilds):
    gid = snow(9e7)
    emo = [{"id": str(5000 + g * 100 + i), "name": f"{n}{g or ''}", "animated": i % 3 == 0}
           for i, n in enumerate(["wave", "blobcat", "signal", "ok_hand2", "nod", "spin"])]
    stk = [{"id": str(7000 + g * 100 + i), "name": f"sticker {i}", "animated": i == 0} for i in range(5)]
    cat, cat2 = channel(gid, "Text Channels", 4, None, 1), channel(gid, "Projects", 4, None, 2)
    chans = [channel(gid, "welcome", 0, None, 0), cat,
             channel(gid, "general", 0, cat["id"], 0, "Everything that fits **nowhere else**"), channel(gid, "off-topic", 0, cat["id"], 1),
             channel(gid, "news", 5, cat["id"], 2), channel(gid, "Lounge", 2, cat["id"], 3), cat2] + \
            [channel(gid, n, 0, cat2["id"], i) for i, n in enumerate(["relay", "antennas", "a-channel-with-a-really-long-name-here", "logs"])]
    roles = [{"id": str(8000 + g * 10), "name": "Operators", "color": 0x9cbfae, "position": 2, "permissions": "268435462", "hoist": True},
             {"id": str(8001 + g * 10), "name": "Listeners", "color": 0xe0907c, "position": 1, "permissions": "0"},
             {"id": gid, "name": "@everyone", "color": 0, "position": 0, "permissions": "70368745245760"}]
    GUILDS.append({"id": gid, "properties": {"name": ["Night Relay", "Tiny Museum", "Kernel Garden", "Rain Club"][g % 4] + (f" {g}" if g > 3 else ""),
                   "icon": f"g{g}" if g % 2 == 0 else None, "owner_id": "1000" if g == 0 else "1002"}, "roles": roles, "channels": chans, "emojis": emo, "stickers": stk,
                   "members": [{"user": u, "nick": None, "avatar": "own" if i == 6 else None, "joined_at": "2025-03-04T10:00:00Z", "roles": [roles[i % 2]["id"]]} for i, u in enumerate(USERS)]})
for i in (1, 2, 3):
    DMS.append({"id": snow(8e6), "type": 1, "recipients": [USERS[i]], "last_message_id": None})
DMS.append({"id": snow(8e6), "type": 3, "name": "Trip planning", "recipients": USERS[4:7], "last_message_id": None})

for c in [c for g in GUILDS for c in g["channels"] if c["type"] in (0, 5, 2)] + DMS:
    n = 260 if c.get("name") == "general" else 14
    t = 86400 * 3.0
    out = []
    for i in range(n):
        out.append(message(c["id"], rnd.choice(USERS[1:] if rnd.random() < .8 else USERS[:1]), say(), t * (1 - i / n) + 900))
    MSGS[c["id"]] = out
    c["last_message_id"] = out[-1]["id"]
    READ[c["id"]] = {"id": c["id"], "last_message_id": out[-1]["id"], "mention_count": 0}

G0 = GUILDS[0]
# Nobody may write in the third server's "news", and "logs" there is only for Operators.
for name, over in [("news", [(0, 1 << 11, 0)]), ("logs", [(0, 1 << 11, 0), (1, 0, 1 << 11)])]:
    g = GUILDS[2]
    c = next(c for c in g["channels"] if c["name"] == name)
    c["permission_overwrites"] = [{"id": g["id"] if n == 0 else g["roles"][0]["id"], "type": 0, "allow": str(allow), "deny": str(deny)} for n, deny, allow in over]
GEN = next(c for c in G0["channels"] if c["name"] == "general")
RELAY = next(c for c in G0["channels"] if c["name"] == "relay")
E = G0["emojis"]


def rich(cid):
    a = message(cid, USERS[1], f"Morning <:{E[1]['name']}:{E[1]['id']}> did the relay hold overnight, <@1000>? Notes are in <#{RELAY['id']}> and https://example.org/log/2026", 800, mentions=[ME])
    b = message(cid, USERS[2], "It did. Three things:\n- **bold**, *italic*, ~~gone~~ and `inline code`\n- a ||hidden ending|| here\n> quoted from the manual\n```sh\nsudo relayctl status --all\nuptime 14h\n```", 760, type=19, referenced_message=a)
    b["reactions"] = [{"emoji": {"id": None, "name": "👍"}, "count": 3, "me": True}, {"emoji": E[0], "count": 1, "me": False}]
    c = message(cid, USERS[3], "", 640, attachments=[{"id": snow(), "filename": "sunrise.png", "size": 482133, **pic("sunrise", 1600, 900)}])
    d = message(cid, USERS[3], "https://klipy.com/gifs/spin", 600, embeds=[{"type": "gifv", "url": "https://klipy.com/gifs/spin", "thumbnail": pic("spin.gif", 320, 240, "image/webp", 32), "video": pic("v.mp4", 320, 240, "video/mp4")}])
    e = message(cid, USERS[4], "Release notes are up https://example.org/relay/2.4", 420, embeds=[{"type": "link", "url": "https://example.org/relay/2.4", "title": "Relay 2.4", "description": "Quieter retries, and a **new** log format.", "color": 0x9cbfae, "provider": {"name": "example.org"}, "thumbnail": pic("card", 600, 300)}])
    f = message(cid, USERS[4], "", 400, attachments=[{"id": snow(), "filename": "relay-2.4.tar.zst", "size": 18200000, "url": f"{BASE}/files/x", "proxy_url": f"{BASE}/files/x", "content_type": "application/zstd"}])
    g = message(cid, USERS[5], "🎉🎉 <a:" + E[0]["name"] + ":" + E[0]["id"] + ">", 300)
    h = message(cid, USERS[6], "", 200, stickers=[G0["stickers"][1]])
    i = message(cid, USERS[7], "日本語もだいじょうぶ、العربية too, plus Ünïcödé and 👩‍👩‍👧 in the middle of a line that is long enough to wrap at least once in a normal window", 100, edited_timestamp="2026-01-01T00:00:00Z")
    j = message(cid, USERS[4], "", 90, embeds=[{"type": "rich", "author": {"name": "Server Ownership", "proxy_icon_url": BASE + "/files/owner"}, "title": "SERVER LOCKDOWN",
        "description": "The server is now under a **planned, temporary lockdown**.\n\n**The server is not in trouble.** Channels are locked intentionally.\n\nDo not ask <@1001>.",
        "color": 0xe04b5a, "timestamp": time.strftime("%Y-%m-%dT%H:%M:%S.000Z", time.gmtime()), "image": {"url": "https://example.org/x.png", "proxy_url": f"{BASE}/files/broken", "width": None, "height": None, "flags": 0}}])
    j["reactions"] = [{"emoji": {"id": None, "name": n}, "count": c, "me": False} for n, c in [("✅", 396), ("6️⃣", 108), ("🇷", 85), ("😳", 48)]] + [{"emoji": E[1], "count": 77, "me": False}]
    return [a, b, c, d, e, f, g, h, i, j]


def scene(cid):
    """A short, tidy conversation for screenshots."""
    a = message(cid, USERS[3], "Took the long way home and the valley looked like this", 1500,
                attachments=[{"id": snow(), "filename": "valley.png", "size": 482133, **pic("valley", 1600, 760)}])
    a["reactions"] = [{"emoji": {"id": None, "name": "😍"}, "count": 4, "me": True}, {"emoji": E[1], "count": 2, "me": False}]
    b = message(cid, USERS[1], f"That light! <:{E[4]['name']}:{E[4]['id']}> Which trail is this?", 1380, type=19, referenced_message=a)
    c = message(cid, USERS[3], "The one behind the relay station, **north side**. Go before 7, it's gone by 8.", 1300)
    d = message(cid, USERS[4], "", 700, embeds=[{"type": "rich", "title": "Relay 2.4 is out", "url": "https://example.org/relay/2.4",
        "description": "Quieter retries, a **new** log format and half the memory.", "color": 0x9cbfae, "thumbnail": pic("dunes", 300, 300)}])
    e = message(cid, USERS[2], "Updated both nodes, no trouble at all:\n```sh\nrelayctl update --all\n2 nodes updated, 0 failed\n```", 500)
    e["reactions"] = [{"emoji": {"id": None, "name": "🎉"}, "count": 3, "me": False}]
    f = message(cid, USERS[6], "Saturday, same trail, who's in? <@1000>", 200, mentions=[ME])
    return [a, b, c, d, e, f]


OFF = next(c for c in G0["channels"] if c["name"] == "off-topic")
MSGS[OFF["id"]] += scene(OFF["id"])
OFF["last_message_id"] = MSGS[OFF["id"]][-1]["id"]
READ[OFF["id"]]["last_message_id"] = OFF["last_message_id"]
extra = rich(GEN["id"])
MSGS[GEN["id"]][0]["content"] = "First post"
MSGS[GEN["id"]] += extra
GEN["last_message_id"] = extra[-1]["id"]
READ[GEN["id"]].update(last_message_id=extra[3]["id"], mention_count=1)
READ[DMS[0]["id"]].update(last_message_id=MSGS[DMS[0]["id"]][-3]["id"], mention_count=2)
READ[RELAY["id"]]["last_message_id"] = MSGS[RELAY["id"]][-2]["id"]


def pb(no, data):
    data = data if isinstance(data, bytes) else data.encode()
    def var(n):
        o = b""
        while n > 127:
            o += bytes([n & 127 | 128]); n >>= 7
        return o + bytes([n])
    return var(no << 3 | 2) + var(len(data)) + data


prefs = pb(20, b"".join(pb(2, s) for s in ["unicode:thumbsup", "unicode:heart", f"custom:{G0['id']}:{E[1]['id']}"])) + \
    pb(40, pb(1, pb(1, RELAY["id"]) + pb(2, G0["id"])) + pb(1, pb(1, DMS[0]["id"]) + pb(2, "@me")))
SETTINGS = {"status": "online", "custom_status": None, "profile_privacy": 0, "friend_source_flags": 4, "default_guilds_restricted": False,
            "bot_default_guilds_restricted": False, "restricted_guilds": [], "guild_folders": [], "synced_preferences": base64.b64encode(prefs).decode()}


def gif(i):
    w, h = 220, rnd.choice([124, 165, 220, 280])
    u = f"{BASE}/files/gif{i}.gif?w0={w}&h0={h}"
    return {"id": f"gif{i}", "provider": "klipy", "title": f"gif number {i}", "url": f"https://klipy.com/gifs/{i}", "width": w, "height": h,
            "media": {"tinywebp": {"src": u, "proxy_src": u, "width": w, "height": h}}}


GIFS = [gif(i) for i in range(30)]
FAVS = []


def fav_gif(g):
    m = g["media"]["tinywebp"]
    return {"id": snow(), "kind": "gif", "name": g["title"], "url": g["url"], "proxy_url": m["proxy_src"], "width": m["width"], "height": m["height"],
            "content_type": "image/webp", "media": g["media"], "source": {"type": "url", "url": g["url"]}, "is_gifv": True}


for i in range(8):
    FAVS.append(fav_gif(GIFS[i * 2]))
p = pic("saved", 500, 400)
FAVS.insert(2, {"id": snow(), "kind": "image", "name": "saved picture", "url": p["url"], "proxy_url": p["proxy_url"], "width": 500, "height": 400,
                "content_type": "image/png", "media": {}, "source": {"type": "url", "url": p["url"]}, "is_gifv": False})

def listed(u, status="online", doing=None):
    role = G0["roles"][int(u["id"]) % 2]["id"]
    return {"member": {"user": u, "nick": None, "roles": [role], "joined_at": "2025-03-04T10:00:00Z",
                       "presence": {"status": status, "custom_status": {"text": doing} if doing else None}}}


def group(gid, people):
    return [{"group": {"id": gid, "count": len(people)}}, *people]


CROWD = [user(100 + i, f"{a} {b}", i % 4 != 0) for i, (a, b) in enumerate((a, b) for b in ["Vale", "Marsh", "Holt", "Reyes", "Lind", "Okafor", "Sato", "Brandt", "Moss", "Quill", "Ferro", "Dahl"]
         for a in ["Ada", "Ben", "Cleo", "Dov", "Esme", "Finn", "Gus", "Hana", "Ivo", "Jun", "Kit", "Lou"])]
LIST = group(G0["roles"][0]["id"], [listed(USERS[2]), listed(USERS[4], doing="Watching 14 relays"), listed(USERS[6])]) + \
    group("online", [listed(USERS[1], doing="on the mast, back at 6"), listed(USERS[3], "idle"), listed(USERS[0])]) + \
    group("offline", [listed(u, "offline") for u in USERS[5:6] + USERS[7:] + CROWD])

INVITES, BANS = [], []
SOCKS = {}
LOG = []


def emit(t, d):
    with lock:
        for s in list(SOCKS.values()):
            s.event(t, d)


SKIES = [((38, 28, 72), (236, 146, 120), (255, 226, 178)), ((22, 40, 74), (128, 178, 196), (244, 240, 214)),
         ((52, 30, 66), (198, 120, 158), (252, 214, 190)), ((20, 50, 62), (150, 196, 160), (250, 238, 190)),
         ((26, 24, 58), (120, 108, 190), (232, 222, 255))]


def mix(a, b, t):
    return tuple(int(x + (y - x) * t) for x, y in zip(a, b))


def landscape(r, w, h, t):
    """Sky, sun and four rows of hills. `t` runs 0..1 over an animation."""
    dark, warm, sun = r.choice(SKIES)
    sky = Image.new("RGB", (1, 32))
    for y in range(32):
        sky.putpixel((0, y), mix(dark, warm, (y / 31) ** 1.3))
    im = sky.resize((w, h), Image.BICUBIC)
    d = ImageDraw.Draw(im)
    s, x, y = min(w, h) * .11, w * r.uniform(.25, .75), h * (.42 + .06 * math.sin(t * math.tau))
    for i in range(8, 0, -1):
        k = s * (1 + i * .22)
        d.ellipse([x - k, y - k, x + k, y + k], fill=mix(im.getpixel((int(x), int(y))), sun, .07))
    d.ellipse([x - s, y - s, x + s, y + s], fill=sun)
    for i in range(4):
        waves = [(r.uniform(.6, 1.6) * (i + 1), r.uniform(0, 6), r.uniform(.3, 1) / (i + 1)) for _ in range(3)]
        top = [(px, h * (.56 + i * .11) + h * .07 * sum(a * math.sin(px / w * f * 4 + p + t * math.tau) for f, p, a in waves)) for px in range(0, w + 5, 4)]
        d.polygon([(0, h), *top, (w, h)], fill=mix(mix(warm, dark, .45), (12, 10, 24), i / 3.4))
    return im


def blob(r, w, h, t):
    """A small round creature on nothing, for emoji and stickers."""
    n = 256
    im = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    c = tuple(int(v * 255) for v in colorsys.hsv_to_rgb(r.random(), .38, .95))
    dy = 14 * math.sin(t * math.tau)
    for x in (62, 194):
        d.ellipse([x - 34, 34 + dy, x + 34, 118 + dy], fill=mix(c, (30, 20, 50), .25))
    d.ellipse([18, 50 + dy, 238, 244 - dy / 2], fill=c)
    for x in (88, 168):
        d.ellipse([x - 13, 122 + dy, x + 13, 154 + dy], fill=(36, 26, 52))
        d.ellipse([x - 4, 126 + dy, x + 5, 135 + dy], fill=(255, 255, 255))
        d.ellipse([x - 30 if x < 128 else x + 2, 158 + dy, x - 2 if x < 128 else x + 30, 176 + dy], fill=mix(c, (240, 110, 130), .45))
    d.arc([108, 142 + dy, 148, 176 + dy], 20, 160, fill=(36, 26, 52), width=8)
    return im.resize((w, h), Image.LANCZOS)


def crest(r, w, h):
    """An abstract round-cornered picture for people and servers."""
    n = 256
    hue = r.random()
    col = lambda o, s, v: tuple(int(x * 255) for x in colorsys.hsv_to_rgb((hue + o) % 1, s, v))
    im = Image.new("RGB", (n, n), col(0, .5, .38))
    d = ImageDraw.Draw(im)
    a = r.choice([0, 90, 180, 270])
    d.pieslice([-120, -120, 200, 200], a, a + 360, fill=col(.04, .45, .6))
    x, y = r.randrange(90, 170), r.randrange(80, 130)
    d.ellipse([x - 52, y - 52, x + 52, y + 52], fill=col(.12, .3, .96))
    d.ellipse([28, 150, 228, 380], fill=col(.55, .4, .75))
    return im.resize((w, h), Image.LANCZOS)


@functools.lru_cache(256)
def picture(name, w, h, anim):
    def frame(t):
        r = random.Random(name)
        if "/emojis/" in name or "/stickers/" in name:
            return blob(r, w, h, t)
        if "avatars" in name or "/icons/" in name or name == "/files/owner":
            return crest(r, w, h)
        return landscape(r, w, h, t)
    frames = [frame(f / 16) for f in range(16 if anim else 1)]
    b = io.BytesIO()
    if anim:
        frames[0].save(b, "WEBP", save_all=True, append_images=frames[1:], duration=60, loop=0, quality=60)
    else:
        frames[0].save(b, "WEBP", quality=88)
    return b.getvalue()


class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def out(self, v, code=200, kind="application/json"):
        b = v if isinstance(v, bytes) else json.dumps(v).encode()
        self.send_response(code)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)

    def do_GET(self):
        if self.headers.get("Upgrade", "").lower() == "websocket":
            return self.gateway()
        self.api("GET", {})

    def body(self):
        raw = self.rfile.read(int(self.headers.get("Content-Length") or 0)) if not self.headers.get("Transfer-Encoding") else self.chunked()
        kind = self.headers.get("Content-Type", "")
        if kind.startswith("multipart/"):
            edge = re.search("boundary=(.+)", kind)[1].strip('"').encode()
            res, files = {}, []
            for part in raw.split(b"--" + edge)[1:-1]:
                head, data = part[2:-2].split(b"\r\n\r\n", 1)
                name = re.search(rb'name="([^"]+)"', head)[1].decode()
                if name == "payload_json":
                    res = json.loads(data)
                else:
                    files.append((re.search(rb'filename="([^"]+)"', head)[1].decode(), len(data)))
            res["_files"] = files
            return res
        return json.loads(raw) if raw else {}

    def chunked(self):
        b = b""
        while n := int(self.rfile.readline().split(b";")[0], 16):
            b += self.rfile.read(n)
            self.rfile.readline()
        self.rfile.readline()
        return b

    def do_POST(self): self.api("POST", self.body())
    def do_PATCH(self): self.api("PATCH", self.body())
    def do_PUT(self): self.api("PUT", self.body())
    def do_DELETE(self): self.api("DELETE", self.body())

    def api(self, method, b):
        u = urlparse(self.path)
        q = {k: v[0] for k, v in parse_qs(u.query).items()}
        path = unquote(u.path)
        if path == "/.well-known/fluxer":
            return self.out({"endpoints": {"api_public": f"{BASE}/api", "gateway": BASE.replace("http", "ws") + "/gw", "media": BASE, "webapp": BASE, "invite": "https://fluxer.example"}})
        if not path.startswith("/api/v1"):
            if self.headers.get("Authorization"):
                LOG.append("TOKEN LEAKED TO MEDIA " + path)
            if path == "/log":
                return self.out(LOG)
            if "a0" in path or path == "/files/broken":
                return self.out({"message": "no"}, 404)
            s = int(q.get("size", 0))
            w, h = int(q.get("w0", s or 128)), int(q.get("h0", s or 128))
            if "width" in q:
                h = max(1, h * int(q["width"]) // w); w = int(q["width"])
            return self.out(picture(path, w, h, q.get("animated") == "true"), kind="image/webp")
        path = path[7:]
        if method != "GET":
            LOG.append([method, path, b])
        with lock:
            return self.rest(method, path, q, b)

    def rest(self, method, path, q, b):
        if path == "/auth/handoff/initiate":
            return self.out({"code": "WXYZ-1234", "poll_secret": "s", "expires_at": ""})
        if path.startswith("/auth/handoff/"):
            return self.out({"status": "completed", "token": "mock-token"})
        if self.headers.get("Authorization") != "mock-token":
            return self.out({"message": "Unauthorized"}, 401)
        if m := re.fullmatch(r"/channels/(\d+)/messages", path):
            msgs = MSGS.setdefault(m[1], [])
            if method == "GET":
                v = [x for x in msgs if int(x["id"]) < int(q.get("before", 1 << 63))]
                if "around" in q:
                    i = next((i for i, x in enumerate(msgs) if x["id"] == q["around"]), 0)
                    v = msgs[max(0, i - 25):i + 25]
                if "after" in q:
                    v = [x for x in msgs if int(x["id"]) > int(q["after"])][:int(q.get("limit", 50))]
                return self.out(v[-int(q.get("limit", 50)):][::-1])
            text = b.get("content", "")
            if text == "!fail":
                return self.out({"message": "You can't post here"}, 403)
            if text == "!drop":
                for s in list(SOCKS.values()):
                    s.close()
            if text == "!ping":
                threading.Timer(.2, lambda: self.post(message(m[1], USERS[1], "hey <@1000>", mentions=[ME]))).start()
            x = message(m[1], ME, text, nonce=b.get("nonce"))
            for name, n in b.get("_files", []):
                x["attachments"].append({"id": snow(), "filename": name, "size": n, **pic(name, 640, 360)})
            for sid in b.get("sticker_ids", []):
                x["stickers"] += [s for g in GUILDS for s in g["stickers"] if s["id"] == str(sid)]
            if r := b.get("message_reference"):
                x["type"] = 19
                x["referenced_message"] = next((y for y in msgs if y["id"] == str(r["message_id"])), None)
            if text.startswith("https://klipy.com/gifs/"):
                g = next((g for g in GIFS if g["url"] == text), GIFS[0])
                t = g["media"]["tinywebp"]
                x["embeds"] = [{"type": "gifv", "url": text, "thumbnail": {"url": t["src"], "proxy_url": t["src"], "width": t["width"], "height": t["height"], "content_type": "image/webp", "flags": 32}}]
            self.post(x)
            return self.out(x)
        if m := re.fullmatch(r"/channels/(\d+)/messages/(\d+)", path):
            msgs = MSGS[m[1]]
            x = next((x for x in msgs if x["id"] == m[2]), None)
            if not x:
                return self.out({"message": "Unknown message"}, 404)
            if method == "DELETE":
                msgs.remove(x)
                emit("MESSAGE_DELETE", {"channel_id": m[1], "id": m[2]})
                return self.out(b"", 204)
            if method == "PATCH":
                x["content"] = b["content"]
                x["edited_timestamp"] = "2026-01-01T00:00:00Z"
                emit("MESSAGE_UPDATE", x)
            return self.out(x)
        if m := re.fullmatch(r"/channels/(\d+)/messages/(\d+)/reactions/([^/]+)/@me", path):
            name, _, eid = m[3].partition(":")
            emoji = {"id": eid or None, "name": name}
            emit("MESSAGE_REACTION_" + ("ADD" if method == "PUT" else "REMOVE"), {"channel_id": m[1], "message_id": m[2], "user_id": ME["id"], "emoji": emoji})
            return self.out(b"", 204)
        if m := re.fullmatch(r"/channels/(\d+)/messages/(\d+)/ack", path):
            READ[m[1]].update(last_message_id=m[2], mention_count=0)
            emit("MESSAGE_ACK", {"channel_id": m[1], "message_id": m[2], "mention_count": 0})
            return self.out(b"", 204)
        if path in ("/gifs/trending", "/gifs/search"):
            return self.out([g for g in GIFS if q.get("q", "") in g["title"]])
        if path == "/users/@me/favorites/search":
            return self.out({"items": [f for f in FAVS if q["q"] in f["name"]], "next_cursor": None})
        if path == "/users/@me/favorites":
            if method == "GET":
                return self.out({"items": FAVS, "next_cursor": None})
            g = next((g for g in GIFS if g["url"] in json.dumps(b)), GIFS[0])
            FAVS.insert(0, fav_gif(g))
            emit("FAVORITE_ITEM_CREATE", FAVS[0])
            return self.out(FAVS[0])
        if m := re.fullmatch(r"/users/@me/favorites/(\d+)", path):
            FAVS[:] = [f for f in FAVS if f["id"] != m[1]]
            emit("FAVORITE_ITEM_DELETE", {"id": m[1]})
            return self.out(b"", 204)
        if path == "/users/@me/settings":
            if method == "PATCH":
                SETTINGS.update(b)
                emit("USER_SETTINGS_UPDATE", SETTINGS)
            return self.out(SETTINGS)
        if path == "/users/@me":
            if method == "PATCH":
                if len(b.get("global_name") or "") > 32:
                    return self.out({"message": "Input Validation Error", "errors": [{"path": "global_name", "message": "Display name is too long"}]}, 400)
                for k, v in b.items():
                    if k in ("avatar", "banner"):
                        assert v is None or v.startswith("data:image/png;base64,iVBOR")
                        v = v and f"new{k}"
                    (ME if k in ("avatar", "global_name") else MINE)[k] = v
                emit("USER_UPDATE", {**ME, **MINE, "email": "you@example.org"})
            return self.out({**ME, **MINE, "email": "you@example.org"})
        if m := re.fullmatch(r"/users/(\d+)/profile", path):
            u = next((u for u in USERS if u["id"] == m[1]), None)
            if not u:
                return self.out({"message": "Unknown user"}, 404)
            if u is ME:
                return self.out({"user": u, "user_profile": MINE, "timezone_offset": None})
            return self.out({"user": u, "user_profile": {"bio": "Keeps the **relay** running. Ask me about <#%s> or https://example.org" % RELAY["id"], "pronouns": "they/them",
                "banner": "b1" if int(m[1]) % 2 else None, "accent_color": 0x3355aa}, "guild_member": {"user": u, "roles": [], "joined_at": "2025-03-04T10:00:00Z"},
                "guild_member_profile": None, "profile_badges": [{"key": "x", "label": "Staff"}], "mutual_friends": [USERS[2], USERS[3]],
                "mutual_guilds": [{"id": g["id"], "nick": "Relay keeper" if g is G0 else None} for g in GUILDS],
                "connected_accounts": [{"id": "1", "type": "domain", "name": "example.org", "verified": True, "url": "https://example.org"}, {"id": "2", "type": "bluesky", "name": "relay.example", "verified": True, "url": None}], "timezone_offset": 540})
        if path == "/users/@me/channels":
            u = next(u for u in USERS if u["id"] == b["recipient_id"])
            c = {"id": snow(), "type": 1, "recipients": [u], "last_message_id": None}
            DMS.append(c)
            MSGS[c["id"]] = []
            return self.out(c)
        if a := self.admin(method, path, b):
            return self.out(*a)
        if path == "/search/messages":
            chans = [c for g in GUILDS if g["id"] == b.get("context_guild_id") for c in g["channels"]] or [{"id": b["context_channel_id"]}]
            ids = b.get("channel_ids") or [c["id"] for c in chans]
            v = [x for c in ids for x in MSGS.get(c, []) if b.get("content", "").lower() in x["content"].lower()
                 and ("author_id" not in b or x["author"]["id"] in b["author_id"]) and ("image" not in b.get("has", []) or x["attachments"])]
            v.sort(key=lambda x: -int(x["id"]))
            n = b["page"] * 25
            return self.out({"messages": v[n - 25:n], "channels": [], "total": len(v), "hits_per_page": 25, "page": b["page"]})
        if path == "/read-states/ack":
            return self.out({"read_states": []})
        if m := re.fullmatch(r"/users/@me/guilds/(\d+)/settings", path):
            return self.out({"guild_id": m[1], "message_notifications": 3, "muted": False, "suppress_everyone": False, "suppress_roles": False, "channel_overrides": None, **b})
        if path.endswith("/typing") or path == "/gifs/register-share" or path == "/auth/logout":
            return self.out(b"", 204)
        LOG.append(f"UNKNOWN ROUTE {method} {path}")
        self.out({"message": "Unknown route"}, 404)

    def admin(self, method, path, b):
        """Server settings: applies a change and tells everyone about it."""
        if m := re.fullmatch(r"/channels/(\d+)/messages/pins", path):
            return ({"items": [{"message": x, "pinned_at": "2026-01-01T00:00:00Z"} for x in MSGS[m[1]] if x.get("pinned")], "has_more": False},)
        if m := re.fullmatch(r"/channels/(\d+)/pins/(\d+)", path):
            x = next(x for x in MSGS[m[1]] if x["id"] == m[2])
            x["pinned"] = method == "PUT"
            emit("MESSAGE_UPDATE", x)
            return b"", 204
        if m := re.fullmatch(r"/channels/(\d+)/invites", path):
            INVITES.append({"code": f"relay{len(INVITES)}", "inviter": ME, "channel": {"id": m[1], "name": "general", "type": 0}, "uses": 0, "max_uses": 0, "expires_at": "2026-12-31T12:00:00.000Z"})
            return (INVITES[-1],)
        if m := re.fullmatch(r"/invites/(\w+)", path):
            INVITES[:] = [i for i in INVITES if i["code"] != m[1]]
            return b"", 204
        if m := re.fullmatch(r"/channels/(\d+)", path):
            c = next(c for g in GUILDS for c in g["channels"] if c["id"] == m[1])
            if method == "DELETE":
                next(g for g in GUILDS if g["id"] == c["guild_id"])["channels"].remove(c)
                emit("CHANNEL_DELETE", c)
                return b"", 204
            c.update(b)
            emit("CHANNEL_UPDATE", c)
            return (c,)
        m = re.fullmatch(r"/guilds/(\d+)(?:/(\w+)(?:/(@?\w+)(?:/roles/(\d+))?)?)?", path)
        if not m:
            return None
        g = next(g for g in GUILDS if g["id"] == m[1])
        kind, i, rid = m[2], m[3], m[4]
        if not kind:
            g["properties"].update(b)
            emit("GUILD_UPDATE", {"id": g["id"], **g["properties"]})
        elif kind == "invites":
            return (INVITES,)
        elif kind == "bans":
            if method == "GET":
                return (BANS,)
            BANS[:] = [x for x in BANS if x["user"]["id"] != i]
            if method == "PUT":
                BANS.append({"user": next(u for u in USERS if u["id"] == i), "reason": None})
        elif kind == "channels":
            c = channel(g["id"], b["name"], b["type"], b.get("parent_id"), 9)
            g["channels"].append(c)
            MSGS[c["id"]] = []
            emit("CHANNEL_CREATE", c)
        elif kind == "roles":
            r = next((r for r in g["roles"] if r["id"] == i), None)
            if method == "DELETE":
                g["roles"].remove(r)
                emit("GUILD_ROLE_DELETE", {"guild_id": g["id"], "role_id": i})
                return b"", 204
            if not r:
                r = {"id": snow(), "color": 0, "position": 1, "permissions": "0", "hoist": False, "mentionable": False}
                g["roles"].append(r)
            r.update(b)
            emit("GUILD_ROLE_UPDATE", {"guild_id": g["id"], "role": r})
        elif kind == "emojis":
            e = next(e for e in g["emojis"] if e["id"] == i)
            g["emojis"].remove(e) if method == "DELETE" else e.update(b)
            emit("GUILD_EMOJIS_UPDATE", {"guild_id": g["id"], "emojis": g["emojis"]})
        elif kind == "members":
            x = next(x for x in g["members"] if x["user"]["id"] == (ME["id"] if i == "@me" else i))
            if rid:
                x["roles"] = [r for r in x["roles"] if r != rid] + ([rid] if method == "PUT" else [])
            elif method == "PATCH":
                x.update(b)
            emit("GUILD_MEMBER_UPDATE", {"guild_id": g["id"], **x})
        return b"", 204

    def post(self, m):
        with lock:
            MSGS[m["channel_id"]].append(m)
            for c in [c for g in GUILDS for c in g["channels"]] + DMS:
                if c["id"] == m["channel_id"]:
                    c["last_message_id"] = m["id"]
                    m["guild_id"] = c.get("guild_id")
        emit("MESSAGE_CREATE", m)

    # ---- gateway ----

    def gateway(self):
        key = self.headers["Sec-WebSocket-Key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
        self.send_response(101)
        for k, v in [("Upgrade", "websocket"), ("Connection", "Upgrade"), ("Sec-WebSocket-Accept", base64.b64encode(hashlib.sha1(key.encode()).digest()).decode())]:
            self.send_header(k, v)
        self.end_headers()
        self.close_connection = True
        self.seq = 0
        self.wl = threading.Lock()
        self.frame({"op": 10, "d": {"heartbeat_interval": 41250}})
        try:
            while True:
                a, n = self.rfile.read(2)
                n &= 127
                if n == 126:
                    n = struct.unpack(">H", self.rfile.read(2))[0]
                mask = self.rfile.read(4)
                d = bytes(c ^ mask[i % 4] for i, c in enumerate(self.rfile.read(n)))
                if a & 15 == 8:
                    break
                if a & 15 == 1:
                    self.op(json.loads(d))
        except (ValueError, OSError):
            pass
        with lock:
            SOCKS.pop(id(self), None)

    def op(self, f):
        LOG.append(["WS", f["op"], f["d"] if f["op"] != 2 else "identify"])
        if f["op"] == 1:
            self.frame({"op": 11})
        elif f["op"] in (2, 6):
            with lock:
                SOCKS[id(self)] = self
                if f["op"] == 6:
                    return self.event("RESUMED", {})
                self.event("READY", {"session_id": "s1", "user": ME, "guilds": GUILDS, "private_channels": DMS, "users": USERS,
                                     "relationships": [{"id": "1002", "type": 1, "nickname": "Teddy"}], "read_states": list(READ.values()),
                                     "user_settings": SETTINGS, "user_guild_settings": []})
        elif f["op"] == 14:
            for gid, sub in f["d"]["subscriptions"].items():
                for cid, ranges in sub.get("member_list_channels", {}).items():
                    if ranges:
                        self.members(gid, cid, ranges)

    def members(self, gid, cid, ranges):
        ops = [{"op": "SYNC", "range": [a, b], "items": LIST[a:b + 1]} for a, b in ranges if a < len(LIST)]
        groups = [x["group"] for x in LIST if "group" in x]
        # Each server has roles of its own.
        n = next(i for i, g in enumerate(GUILDS) if g["id"] == gid)
        ops = json.loads(re.sub(r'"800([01])"', lambda m: f'"{8000 + n * 10 + int(m[1])}"', json.dumps(ops)))
        # The first server's roles are the only ones used as headings.
        self.event("GUILD_MEMBER_LIST_UPDATE", {"guild_id": gid, "id": "everyone", "channel_id": cid, "member_count": len(LIST) - len(groups),
                                                "online_count": 9, "groups": groups, "ops": ops})

    def event(self, t, d):
        self.seq += 1
        self.frame({"op": 0, "t": t, "s": self.seq, "d": d})

    def frame(self, v):
        b = json.dumps(v).encode()
        head = b"\x81" + (bytes([len(b)]) if len(b) < 126 else b"\x7e" + struct.pack(">H", len(b)) if len(b) < 65536 else b"\x7f" + struct.pack(">Q", len(b)))
        with self.wl:
            try:
                self.wfile.write(head + b)
            except OSError:
                pass

    def close(self):
        import socket
        try:
            self.connection.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass


class S(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True

    def handle_error(self, request, client_address):
        # A client that hangs up is normal.
        if not isinstance(sys.exception(), OSError):
            super().handle_error(request, client_address)


print("ready", flush=True)
S(("127.0.0.1", opt.port), H).serve_forever()
