#!/usr/bin/env python3
"""A small fake Fluxer for testing the client without an account.

Usage: mock_server.py [--port 8471] [--guilds 4]
Serves discovery, the REST routes the client uses, pictures and the gateway on
one port. Everything lives in memory. Needs Pillow for the pictures.
Messages with special text trigger things: "!drop" closes the gateway,
"!ping" makes someone mention you, "!soon" the same after three seconds, "!fail" is rejected, "!befriend" brings a
friend request, "!callme" makes the other person of a direct message call you,
"!film" brings a film from another site, and a page with one, "!stir" has people
come, leave and be banned, "!expire" ends the session, "!crowd" has strangers come and leave, "!everyone" lets
everyone write in a channel.
"""
import argparse, base64, colorsys, functools, gzip, hashlib, hmac, io, json, math, random, re, socketserver, struct, sys, threading, time
from http.server import BaseHTTPRequestHandler
from urllib.parse import parse_qs, unquote, urlparse
from PIL import Image, ImageDraw
import mock_places

ap = argparse.ArgumentParser()
ap.add_argument("--port", type=int, default=8471)
ap.add_argument("--guilds", type=int, default=4)
ap.add_argument("--layout", action="store_true")
ap.add_argument("--devices", action="store_true")
ap.add_argument("--instance", choices=["first", "second"])
ap.add_argument("--uploads", action="store_true")
ap.add_argument("--gif-previews", action="store_true")
ap.add_argument("--first", action="store_true", help="two failed codes and a new account")
ap.add_argument("--faults", action="store_true", help="drop connections and interrupt requests")
ap.add_argument("--speed", action="store_true", help="large server for tests/speed.py")
ap.add_argument("--lose", action="store_true", help="drop the first question about members, as Fluxer does under load")
ap.add_argument("--voice", metavar="URL KEY SECRET", nargs=3, help="a real LiveKit server for calls")
ap.add_argument("--token", help="the session this server gives and takes")
ap.add_argument("--name", help="what you are called here")
opt = ap.parse_args()
BASE = f"http://127.0.0.1:{opt.port}"
opt.token = opt.token or ("other-token" if opt.instance == "second" else "mock-token")
rnd = random.Random(4)
lock = threading.RLock()
EPOCH = 1420070400000
# Sessions that this server gave and that are over.
ENDED = []
_n = 0


def snow(ago=0.0):
    global _n
    _n += 1
    return str((int((time.time() - ago) * 1000) - EPOCH) << 22 | _n % 4096)


def token(who, room):
    b = lambda x: base64.urlsafe_b64encode(x).rstrip(b"=")
    now = int(time.time())
    body = {"iss": opt.voice[1], "sub": who, "nbf": now - 9, "exp": now + 600, "video": {"room": room, "roomJoin": True, "canPublish": True, "canSubscribe": True}}
    head = b(b'{"alg":"HS256","typ":"JWT"}') + b"." + b(json.dumps(body).encode())
    return (head + b"." + b(hmac.new(opt.voice[2].encode(), head, hashlib.sha256).digest())).decode()


def user(i, name, avatar=True):
    return {"id": str(1000 + i), "username": name.lower(), "global_name": name, "avatar": f"a{i}" if avatar else None, "bot": False, "discriminator": f"{i % 10000:04}"}


NAMES = ["You", "Mira", "Theo", "Juniper", "Okonkwo", "Sasha", "Beatriz", "Kaito"]
USERS = [user(i, n, i % 3 != 2) for i, n in enumerate(NAMES)]
USERS[4]["bot"] = True
# A picture that moves.
USERS[3]["avatar"] = "a_3"
ME = USERS[0]
ME["nsfw_allowed"] = True
if opt.name:
    ME.update(username=opt.name.lower(), global_name=opt.name, avatar="d7")
MINE = {"hidden_profile_badges": ["custom:99", "partner"], "bio": "Night shift at the relay.", "pronouns": None, "accent_color": 0x9cbfae, "banner": None, "traits": ["premium"]}
# The own profile in single servers.
THERE = {}
GUILDS, DMS, MSGS, READ = [], [], {}, {}
RINGING = {}
THREADS, JOINED = [], {}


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


def system_lines(server, cid):
    """One of every line Fluxer writes itself, and one from a newer Fluxer."""
    who, other = USERS[1], USERS[2]
    at = {"channel_id": cid, "message_id": MSGS[cid][0]["id"]}
    now = time.time()
    iso = lambda t: time.strftime("%Y-%m-%dT%H:%M:%S.000Z", time.gmtime(t))
    poll = [{"name": k, "value": v} for k, v in [("poll_question_text", "Where to next?"), ("total_votes", "8"),
            ("victor_answer_id", "1"), ("victor_answer_text", "The north ridge"), ("victor_answer_votes", "5")]]
    lines = [(7, {}), (6, {"message_reference": at}), (18, {"content": "Spare parts", "message_reference": {"channel_id": THREADS[0]["id"]}}),
             (1, {"mentions": [other]}), (2, {"mentions": [other]}), (2, {"mentions": [who]}), (4, {"content": "base camp"}), (5, {}),
             (12, {"content": "Relay Works #news"}),
             (3, {"call": {"participants": [who["id"]], "ended_timestamp": iso(now + 3900)}}),
             (3, {"call": {"participants": [who["id"], ME["id"]], "ended_timestamp": iso(now + 125)}}),
             (3, {"call": {"participants": [who["id"]], "ended_timestamp": None}}),
             (46, {"message_reference": at, "embeds": [{"type": "poll_result", "fields": poll}]}),
             (27, {"content": "Open questions", "mention_everyone": True}), (31, {"content": "Night routes"}), (29, {}), (30, {}),
             (28, {"content": "Night routes"}), (28, {"flags": 1 << 24}), (21, {}), (77, {})]
    for kind, more in lines:
        server.post(message(cid, who, more.pop("content", ""), 0, type=kind, **more))
    server.post(message(cid, who, "A note from **Fluxer** itself.", 0, type=99))


def looks(server, cid):
    """What Fluxer lays out in its own way: every sort of block, replies to pictures, forwards and mentions."""
    who, other = USERS[1], USERS[2]
    server.post(message(cid, who, "# Settings page\n\nPick a **language** and a `theme`.\n## Lists\n- one\n- two\n  - inside two\n    - deeper\n- three\n\n1. first\n2. second\n\n"
                        "### Quotes\n> What was said\n> over two lines\n\nAfter a blank line.\n```\nnyxr --help\n```\n-# Small print, with a [link](https://example.org).", 0))
    picture = message(cid, other, "", 0, attachments=[{"id": snow(), "filename": "ridge.png", "size": 1000, **pic("ridge", 320, 120)}])
    server.post(picture)
    server.post(message(cid, who, "Nice one", 0, type=19, referenced_message=picture, mentions=[other]))
    server.post(message(cid, who, "Gone already", 0, type=19, referenced_message=None))
    far = next(c for c in GUILDS[1]["channels"] if c["name"] == "general")
    for at in (RELAY["id"], far["id"], "4"):
        server.post(message(cid, other, "", 0, message_reference={"type": 1, "channel_id": at, "message_id": MSGS.get(at, [{"id": "5"}])[-1]["id"]},
                            message_snapshots=[{"content": "The signal holds **all night** now.\nFrom the new mast.", "attachments": [], "embeds": [], "stickers": []}]))
    server.post(message(cid, who, f"Emoji 🎉 and <:{E[0]['name']}:{E[0]['id']}> and <:lamp:5999>", 0, stickers=GUILDS[0]["stickers"][:1],
                        reactions=[{"emoji": E[0], "count": 2, "me": False}, {"emoji": {"id": None, "name": "👍"}, "count": 3, "me": False}]))
    server.post(message(cid, other, f"<@{ME['id']}> can you look at <#{RELAY['id']}>?", 0, mentions=[ME]))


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
             channel(gid, "general", 0, cat["id"], 0, "Everything that fits **nowhere else**. See the channel guide for more details.\nhttps://example.org/guide <:nod:5004>"), channel(gid, "off-topic", 0, cat["id"], 1),
             channel(gid, "news", 5, cat["id"], 2), channel(gid, "Lounge", 2, cat["id"], 3), cat2] + \
            [channel(gid, n, 0, cat2["id"], i) for i, n in enumerate(["relay", "antennas", "a-channel-with-a-really-long-name-here", "logs"])]
    if opt.instance and not g:
        # Same account and channel IDs on two unrelated instances.
        chans[2]["id"] = "900000000000000001"
    roles = [{"id": str(8000 + g * 10), "name": "Operators", "color": 0x9cbfae, "position": 2, "permissions": "268435462", "hoist": True,
              "icon": "operator" if g == 0 else None},
             {"id": str(8001 + g * 10), "name": "Listeners", "color": 0xe0907c, "position": 1, "permissions": "0", "hoist": g == 0,
              "unicode_emoji": "\U0001f6e1\ufe0f" if g == 0 else None},
             {"id": gid, "name": "@everyone", "color": 0, "position": 0, "permissions": "70368745245760"}]
    features = ["VANITY_URL", "CHANNEL_THREADS", "SELF_ASSIGNABLE_ROLES", "SELF_ASSIGNABLE_ROLES_ENABLED", "BANNER", "INVITE_SPLASH"]
    GUILDS.append({"id": gid, "properties": {"features": features + (["MEMBER_DMS_DISABLED"] if g == 1 else []),
                   "name": ["Night Relay", "Tiny Museum", "Kernel Garden", "Rain Club"][g % 4] + (f" {g}" if g > 3 else ""),
                   "icon": f"g{g}" if g % 2 == 0 else None, "owner_id": "1000" if g == 0 else "1002"}, "roles": roles, "channels": chans, "joined_at": "2025-03-04T10:00:00Z", "emojis": emo, "stickers": stk,
                   "members": [{"user": u, "nick": None, "avatar": "own" if i == 6 else None, "joined_at": "2025-03-04T10:00:00Z", "roles": [roles[i % 2]["id"]]} for i, u in enumerate(USERS)]})
for i in (1, 2, 3):
    DMS.append({"id": snow(8e6), "type": 1, "recipients": [USERS[i]], "last_message_id": None})
DMS.append({"id": snow(8e6), "type": 3, "name": "Trip planning", "owner_id": "1000", "recipients": USERS[4:7], "last_message_id": None})

if opt.layout:
    DMS.append({"id": snow(8e6), "type": 999, "recipients": [], "last_message_id": None})
    for g in GUILDS:
        g["properties"]["banner"] = "skyline"
        g["roles"][0]["icon"] = "operator"
        for c in g["channels"]:
            if c["name"] in ("off-topic", "Lounge", "news"):
                c["permission_overwrites"] = [{"id": g["id"], "type": 0, "allow": "0", "deny": str(1 << (20 if c["type"] == 2 else 10))}]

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
# Never opened, so there is no read state.
del READ[next(c["id"] for c in G0["channels"] if c["name"] == "antennas")]
# Members nobody has heard from yet.
# In no server, and nobody.
LONER, NOBODY = user(60, "Vesna"), 1061
STRANGERS = [user(50, "Ines"), user(51, "Rafael")]
G0["members"] += [{"user": u, "nick": None, "avatar": None, "joined_at": "2025-03-04T10:00:00Z", "roles": [G0["roles"][i]["id"]]} for i, u in enumerate(STRANGERS)]
# A muted server where one channel is muted too. Both have something new.
G1 = {c["name"]: c["id"] for c in GUILDS[1]["channels"]}
for n in ("news", "logs"):
    READ[G1[n]]["last_message_id"] = MSGS[G1[n]][-3]["id"]
QUIET = [{"guild_id": GUILDS[1]["id"], "message_notifications": 3, "muted": True, "mute_config": None, "mobile_push": True,
          "suppress_everyone": False, "suppress_roles": False, "hide_muted_channels": False, "unread_badges": None, "version": 1,
          "channel_overrides": {G1["logs"]: {"collapsed": False, "message_notifications": 3, "muted": True, "mute_config": None, "unread_badges": None}}}]
# Nobody may write in the third server's "news", and "logs" there is only for Operators.
for name, over in [("news", [(0, 1 << 11, 0)]), ("logs", [(0, 1 << 11, 0), (1, 0, 1 << 11)])]:
    g = GUILDS[2]
    c = next(c for c in g["channels"] if c["name"] == name)
    c["permission_overwrites"] = [{"id": g["id"] if n == 0 else g["roles"][0]["id"], "type": 0, "allow": str(allow), "deny": str(deny)} for n, deny, allow in over]
# Two people sit in the first server's Lounge.
LOUNGE = next(c for c in G0["channels"] if c["name"] == "Lounge")
LOUNGE.update(bitrate=96000, user_limit=8)
G0["channels"].append(channel(G0["id"], "Quiet room", 2, LOUNGE["parent_id"], 2))
next(c for c in GUILDS[1]["channels"] if c["name"] == "Lounge")["permission_overwrites"] = [{"id": GUILDS[1]["id"], "type": 0, "allow": "0", "deny": str(1 << 20)}]
VOICE = {}
# A stage in the last server, where this account has no say. One person speaks, two listen.
EVENING = channel(GUILDS[-1]["id"], "Open evening", 13, None, 9)
EVENING["permission_overwrites"] = [{"id": GUILDS[-1]["id"], "type": 0, "allow": str(1 << 32), "deny": "0"}]
GUILDS[-1]["channels"].append(EVENING)
MSGS[EVENING["id"]] = [message(EVENING["id"], USERS[4], t, 600 - i * 60, type=k) for i, (k, t) in enumerate([(27, "Birds of the marsh"), (29, ""), (31, "Birds of the marsh, part 2")])]
EVENING["last_message_id"] = MSGS[EVENING["id"]][-1]["id"]
READ[EVENING["id"]] = {"id": EVENING["id"], "last_message_id": EVENING["last_message_id"], "mention_count": 0}
STAGES = {EVENING["id"]: "Birds of the marsh, part 2"}
# So many join that the first try has to wait.
FULL = {EVENING["id"]: 1}


def is_stage(chan):
    return any(c["id"] == chan and c["type"] == 13 for g in GUILDS for c in g["channels"])


def live(chan):
    gid = next(g["id"] for g in GUILDS for c in g["channels"] if c["id"] == chan)
    return {"id": "77", "guild_id": gid, "channel_id": chan, "topic": STAGES.get(chan, ""), "privacy_level": 2, "discoverable_disabled": True, "guild_scheduled_event_id": None}


def counts(chan):
    v = [v for v in VOICE.values() if v["channel_id"] == chan]
    return {"guild_id": live(chan)["guild_id"], "channel_id": chan, "speaker_count": sum(not x["suppress"] and not x["request_to_speak_timestamp"] for x in v),
            "listener_count": sum(x["suppress"] or bool(x["request_to_speak_timestamp"]) for x in v) + 2, "request_count": 0, "video_enabled": True}


def audience(gid, cid, ranges):
    assert is_stage(cid) and any(v["user_id"] == ME["id"] and v["channel_id"] == cid for v in VOICE.values())
    assert len(ranges) <= 3 and all(0 <= start <= end < start + 100 for start, end in ranges)
    rows = [{"user_id": u["id"], "connection_id": "c" + u["id"], "user": {k: v for k, v in u.items() if k != "id"},
             "suppress": True, "nick": None} for u in (USERS[6], USERS[7])]
    rows[0].update(nick="Bea", moderator=True)
    for v in VOICE.values():
        if v["channel_id"] == cid and (v["suppress"] or v["request_to_speak_timestamp"]):
            rows.append({**v, "user": next(u for u in USERS if u["id"] == v["user_id"])})
    return {"guild_id": gid, "channel_id": cid, "count": len(rows),
            "ops": [{"op": "SYNC", "range": [a, b], "items": rows[a:b + 1]} for a, b in ranges]}


def part(u, chan, suppress, asked=None):
    """Someone's part in a stage changes. Becoming a speaker needs a new way in."""
    old = next(v for v in VOICE.values() if v["user_id"] == u["id"] and v["channel_id"] == chan)
    spoke = not old["suppress"] and not old["request_to_speak_timestamp"]
    v = in_voice(u, chan, old["guild_id"], old["connection_id"], suppress=suppress, request_to_speak_timestamp=asked)
    emit("VOICE_STATE_UPDATE", v)
    emit("STAGE_COUNTS_UPDATE", counts(chan))
    if u is ME and spoke != (not suppress and not asked) and not opt.voice:
        emit("VOICE_SERVER_UPDATE", {"token": f"t{v['version']}", "endpoint": BASE.replace("http", "ws"), "connection_id": v["connection_id"], "channel_id": chan, "guild_id": v["guild_id"]})


def in_voice(u, chan, gid=None, conn=None, **kw):
    conn = conn or f"c{u['id']}"
    old = VOICE.get(conn, {"version": 0, "mute": False, "deaf": False, "self_mute": False, "self_deaf": False})
    away = old.get("channel_id") != chan
    kw = {"suppress": is_stage(chan) if away else old["suppress"], "request_to_speak_timestamp": None if away else old["request_to_speak_timestamp"], **kw}
    v = {**old, "guild_id": gid, "channel_id": chan, "user_id": u["id"], "connection_id": conn, "session_id": f"s-{conn}", "self_video": False, "self_stream": False,
         "is_mobile": False, "viewer_stream_keys": [], "member": None, **kw}
    v["version"] += 1
    if gid:
        v["member"] = next(({**m} for g in GUILDS if g["id"] == gid for m in g["members"] if m["user"]["id"] == u["id"]), None)
    VOICE.pop(conn, None)
    if chan:
        VOICE[conn] = v
    return v


in_voice(USERS[1], LOUNGE["id"], G0["id"], self_mute=True)
in_voice(USERS[3], LOUNGE["id"], G0["id"], self_stream=True)
in_voice(USERS[4], EVENING["id"], GUILDS[-1]["id"], suppress=False)
GEN = next(c for c in G0["channels"] if c["name"] == "general")
RELAY = next(c for c in G0["channels"] if c["name"] == "relay")
E = G0["emojis"]


TEXT_FILES = {
    "sample.big.txt": b"a" * (128 * 1024 + 1),
    "sample.hidden.txt": b"Spoiler",
    "sample.redirect.txt": b"Redirect",
    "sample.txt": b"Bring a map and compass.\nRemember the spare battery.",
    "review.md": ("# Review of the relay\n\nThanks for this, it's a lot of good work. The night log, the new mast and the spare batteries are all worth having, and a few things need fixing before winter.\n\n"
                  "## Before the snow\n\n### 1. The mast leans\n- **Steps:** stand below it and look up.\n" + "".join(f"- Note {i}: checked twice\n" for i in range(9, 109)) + "Last line of the review").encode(),
    "sample.rs": b'fn main() {\n    // First, check the weather.\n    let x = 42;\n    if x > 10 {\n        println!("hello");\n    }\n    let y = x + 3;\n    println!("{y}");\n}',
}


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


def iso(ago=0.0):
    return time.strftime("%Y-%m-%dT%H:%M:%S.000Z", time.gmtime(time.time() - ago))


def thread(parent, name, owner, texts, ago=0.0, kind=11, tid=None, archived=False, locked=False, member=None, tags=(), flags=0):
    """A thread with messages, each of them (author, text)."""
    t = channel(parent["guild_id"], name, kind, parent["id"])
    t.update(id=tid or snow(ago), owner_id=owner["id"], message_count=0, member_count=2, applied_tags=list(tags), flags=flags, rate_limit_per_user=0,
             thread_metadata={"archived": archived, "locked": locked, "auto_archive_duration": 4320, "archive_timestamp": iso(ago), "create_timestamp": iso(ago)})
    MSGS[t["id"]] = []
    for i, (who, text) in enumerate(texts):
        m = message(t["id"], who, text, ago * (1 - (i + 1) / (len(texts) + 1)))
        if i == 0 and parent["type"] == 15:
            m["id"] = t["id"]
        MSGS[t["id"]].append(m)
        t["last_message_id"] = m["id"]
        t["message_count"] += 1
    if member is not None:
        JOINED[t["id"]] = {"flags": member, "muted": False}
    THREADS.append(t)
    return t


def seen(t):
    """A thread the way this account gets it."""
    return {**t, "member": {"id": t["id"], "user_id": "1000", **JOINED[t["id"]]}} if t["id"] in JOINED else t


def threads_page(v, more=False, posts=False):
    return {"threads": v, "members": [{"id": t["id"], "user_id": "1000", **JOINED[t["id"]]} for t in v if t["id"] in JOINED], "has_more": more,
            "first_messages": [MSGS[t["id"]][0] for t in v if MSGS[t["id"]]] if posts else None}


# The fourth server can't have threads.
for g in GUILDS[:3]:
    g["threads"] = []
src = MSGS[RELAY["id"]][-4]
FROM = thread(RELAY, "Cable or weather?", USERS[2], [(USERS[2], "Moving this out of the channel."), (USERS[1], "Weather, I would bet on it."), (USERS[5], "The cable is from 2019.")], 7000, tid=src["id"], member=0)
MSGS[FROM["id"]][0].update(type=21, content="", referenced_message=src)
src["thread"] = FROM
SIDE = thread(RELAY, "Spare parts", USERS[1], [(USERS[1], "What do we still need?"), (USERS[3], "Fuses.")], 5000)
MSGS[RELAY["id"]].append(message(RELAY["id"], USERS[1], "Spare parts", 4900, type=18, message_reference={"channel_id": SIDE["id"], "guild_id": G0["id"]}))
RELAY["last_message_id"] = MSGS[RELAY["id"]][-1]["id"]
READ[FROM["id"]] = {"id": FROM["id"], "last_message_id": MSGS[FROM["id"]][1]["id"], "mention_count": 0}
for i in range(60):
    thread(RELAY, f"Old matter {i + 1}", USERS[1 + i % 6], [(USERS[1], say())], 90000 + i * 4000, archived=True)
thread(RELAY, "Keys to the hut", USERS[1], [(USERS[1], "Under the third stone.")], 80000, kind=12, archived=True, member=0)

TAGS = [{"id": str(9000 + i), "name": n, "moderated": i == 3, "emoji_id": E[1]["id"] if i == 1 else None, "emoji_name": "🌧️" if i == 2 else None}
        for i, n in enumerate(["repair", "idea", "weather", "solved"])]
FORUM = channel(G0["id"], "field-reports", 15, next(c["id"] for c in G0["channels"] if c["name"] == "Projects"), 4, "One post for each trip. Say **where** and **when**.")
FORUM.update(available_tags=TAGS, flags=16, default_sort_order=0, default_tag_setting="match_some")
G0["channels"].append(FORUM)
POSTS = [("Read this first", 5, "How to write a report others can use: weather, route, what you changed.", 400000, [], 2), ("East mast, new guy wires", 1, "Replaced all four. The old ones were rusted through at the bottom.", 90000, ["9000", "9003"], 0),
         ("Move the night log to paper?", 3, "Batteries die, pencils don't. Thoughts?", 50000, ["9001"], 0), ("Fog on the ridge until noon", 6, "Could not see the mast from ten steps away.", 9000, ["9002"], 0)]
for name, who, text, ago, tags, flags in POSTS:
    p = thread(FORUM, name, USERS[who], [(USERS[who], text)] + [(USERS[1 + (who + i) % 6], say()) for i in range(who * 2)], ago, tags=tags, flags=flags, member=0 if who == 3 else None)
    if who in (1, 6):
        MSGS[p["id"]][0]["attachments"] = [{"id": snow(), "filename": "trip.png", "size": 1000, **pic(f"trip{who}", 1200, 800)}]
    if who == 3:
        MSGS[p["id"]][0]["reactions"] = [{"emoji": {"id": None, "name": "👍"}, "count": 5, "me": False}]
for i in range(30):
    thread(FORUM, f"Trip {i + 1}", USERS[1 + i % 6], [(USERS[1 + i % 6], say())], 500000 + i * 9000, archived=True, tags=[TAGS[i % 3]["id"]])
FORUM["last_message_id"] = max((t["id"] for t in THREADS if t["parent_id"] == FORUM["id"]), key=int)
READ[FORUM["id"]] = {"id": FORUM["id"], "last_message_id": next(t["id"] for t in THREADS if t["name"].startswith("Move the")), "mention_count": 0}


def links():
    """A message with every sort of link into Fluxer."""
    at = f"{BASE}/channels/{G0['id']}"
    dm = f"{BASE}/channels/@me/{DMS[1]['id']}"
    relay, general = MSGS[RELAY["id"]], MSGS[GEN["id"]]
    return "\n".join([
        f"channel {at}/{RELAY['id']}",
        f"message {at}/{GEN['id']}/{general[0]['id']}",
        f"thread {at}/{SIDE['id']}",
        f"panel {at}/{RELAY['id']}/threads/{FROM['id']}",
        f"direct {dm}",
        f"person {BASE}/users/1001",
        f"server {BASE}/channels/{GUILDS[1]['id']}",
        f"hidden {at}/999999",
        f"elsewhere {BASE}/channels/111/222",
        f"official https://web.fluxer.app/channels/{G0['id']}/{relay[0]['channel_id']}/{relay[0]['id']}",
        f"app fluxer://channels/{G0['id']}/{GEN['id']}",
        f"[my own words]({at}/{RELAY['id']})",
        f"other https://fluxer.com.example.org/channels/{G0['id']}/{RELAY['id']}",
    ])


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
LINKED_ACCOUNTS = [{"id": "test.example", "name": "test.example", "type": "domain", "verified": True, "visibility_flags": "1"},
                   {"id": "did:sample", "name": "night.example", "type": "bsky", "verified": True, "visibility_flags": 2}]
GRANTS = [{"application": {"id": "42", "name": "Orbit"}, "scopes": ["identify", "guilds", "email"], "authorized_at": "2026-03-19T13:00:00Z"},
          {"application": {"id": 43, "name": "Night watch"}, "scopes": ["connections", "bot"], "authorized_at": None}]
SETTINGS = {"status": "online", "custom_status": None, "profile_privacy": 0, "friend_source_flags": 4, "default_guilds_restricted": False,
            "bot_restricted_guilds": [], "group_dm_add_permission_flags": 8, "bot_default_guilds_restricted": False, "restricted_guilds": [], "guild_folders": [], "synced_preferences": base64.b64encode(prefs).decode()}


def gif(i):
    w, h = 220, rnd.choice([124, 165, 220, 280])
    u = f"{BASE}/files/gif{i}.gif?w0={w}&h0={h}"
    return {"id": f"gif{i}", "provider": "klipy", "title": f"gif number {i}", "url": f"https://klipy.com/gifs/{i}", "width": w, "height": h,
            "media": {"tinywebp": {"src": u, "proxy_src": u, "width": w, "height": h}}}


GIFS = [gif(i) for i in range(30)]
# What the translator knows. Anything else is English to it.
TONGUES = {"ich komme heute später": ("I'm coming later today", "de"), "alguien juega hoy": ("is anyone playing today", "es"),
           "このバージョンはまだ試していません": ("I haven't tried this version yet", "ja"),
           "see you later": ("à plus tard", "en")}
FAVS = []


def fav_gif(g):
    k, m = next(iter(g["media"].items()))
    return {"id": snow(), "kind": "gif", "name": g["title"], "url": g["url"], "proxy_url": m["proxy_src"], "width": m["width"], "height": m["height"],
            "content_type": "video/mp4" if k.endswith("mp4") else "image/webp", "media": g["media"], "source": {"type": "url", "url": g["url"]}, "is_gifv": True}


for i in range(8):
    FAVS.append(fav_gif(GIFS[i * 2]))
p = pic("saved", 500, 400)
# One of Fluxer's own that moves, saved from a link: nothing says where its picture is.
FAVS.append({"id": snow(), "kind": "gif", "name": "saved clip", "url": f"{BASE}/files/test.mp4?own=1#favourite", "proxy_url": None, "media": None,
             "content_type": "video/mp4", "width": 320, "height": 180, "size": 37865})
FAVS.insert(2, {"id": snow(), "kind": "image", "name": "saved picture", "url": p["url"], "proxy_url": p["proxy_url"], "width": 500, "height": 400,
                "content_type": "image/png", "media": {}, "source": {"type": "url", "url": p["url"]}, "is_gifv": False})

if opt.gif_previews:
    def format_at(path, w=0, h=0):
        return {"src": BASE + path, "proxy_src": path, "width": w, "height": h}

    for i, title, formats in [
        (30, "fallback preview", {"tinywebp": format_at("/files/picker-refused.webp", 230, 160),
                                  "tinygif": format_at("/files/picker-fallback.gif", 250, 160)}),
        (31, "film preview", {"tinymp4": format_at("/files/picker-film.mp4")}),
    ]:
        g = {**gif(i), "title": title, "media": formats, "width": 0, "height": 0}
        GIFS.append(g)
        FAVS.append(fav_gif(g))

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
# Accounts made and joined just now, all with much the same name.
RAID = [{**user(0, f"free_gifts_{i}"), "id": snow(7200 + 60 * i)} for i in range(6)]
G0["members"] += [{"user": u, "nick": None, "avatar": None, "joined_at": None, "roles": []} for u in RAID]


def whole(g):
    """All that Fluxer tells those who may change a server."""
    general = next((c["id"] for c in g["channels"] if c["name"] == "general"), None)
    roles = [{"id": "3000", "content": "**News**", "max_roles": None, "required_role_ids": [],
              "roles": [{"id": g["roles"][1]["id"], "description": "Hear about station events"}]}] if len(g["roles"]) > 1 else []
    rules = next((c["id"] for c in g["channels"] if c["name"] == "welcome"), None)
    return {"id": g["id"], **g["properties"], "rules_channel_id": rules, "banner": "relay", "system_channel_id": general, "system_channel_flags": 0, "default_message_notifications": 0,
            "verification_level": 1, "explicit_content_filter": 0, "afk_channel_id": None, "afk_timeout": 300, "mfa_level": 0, "nsfw": False,
            "self_assignable_role_sections": roles, **SETUP.get(g["id"], {})}


def search_members(g, b):
    """What a moderator sees of a server's members, the newest first."""
    def one(i, x):
        u = x["user"]
        new = u in RAID
        return {"id": f"{g['id']}:{u['id']}", "user_id": u["id"], "username": u["username"], "discriminator": "0001", "global_name": u.get("global_name"), "nickname": x["nick"],
                "role_ids": x["roles"], "joined_at": int(LATE.get(u["id"]) or BEGAN - (600 + 30 * i if new else 86400 * (3 + i) + 3600)), "is_bot": bool(u.get("bot"))}
    young = b.get("user_created_at_gte")
    # Fluxer takes what is empty for nothing, and nothing isn't a text.
    if b.get("query") == "":
        return {"code": "INVALID_FORM_BODY", "message": "Input validation failed.", "errors": [
            {"path": "query", "code": "INVALID_FORMAT", "message": "The provided value is in an invalid format."}]}, 400
    if LISTING["how"] == "broken":
        return {"code": "TWO_FACTOR_REQUIRED", "message": "Two-factor authentication is required."}, 400
    if LISTING["how"] == "making":
        return {"guild_id": g["id"], "members": [], "total_result_count": 0, "page_result_count": 0, "indexing": True}, 200
    v = [x for x in g["members"] if (b.get("query") or "").lower() in (x["user"]["username"] + (x["nick"] or "")).lower() and (not young or x["user"] in RAID)]
    v = [one(i, x) for i, x in enumerate(v) if set(b.get("role_ids", [])) <= set(x["roles"])]
    v.sort(key=lambda m: m["joined_at"], reverse=b.get("sort_order") != "asc")
    if LISTING["how"] == "old":
        v = [m for m in v if m["joined_at"] < BEGAN - 86400]
    at = b.get("offset", 0)
    return {"guild_id": g["id"], "members": v[at:at + b["limit"]], "total_result_count": len(v), "page_result_count": len(v), "indexing": False}, 200


VISITOR = user(500, "Robin")
BONDS = {"1002": {"id": "1002", "type": 1, "nickname": "Teddy", "user": USERS[2]}, "1001": {"id": "1001", "type": 1, "nickname": None, "user": USERS[1]}}


def bond(uid, kind):
    BONDS[uid] = {"id": uid, "type": kind, "nickname": None, "user": next(u for u in USERS + CROWD + [VISITOR] if u["id"] == uid)}
    emit("RELATIONSHIP_ADD", BONDS[uid])
    return BONDS[uid]


def audit():
    """Sixty entries of every sort, newest first."""
    perms = {"added": ["KICK_MEMBERS"], "removed": ["MENTION_EVERYONE"]}
    kinds = [(31, G0["roles"][0]["id"], {}, [{"key": "permissions_diff", "new_value": perms}]), (72, snow(7200), {"channel_id": GEN["id"]}, []),
             (12, "77", {}, [{"key": "name", "old_value": "old-stuff"}, {"key": "type", "old_value": 0}]), (22, "1005", {}, []), (24, "1003", {}, [{"key": "nick", "old_value": None, "new_value": "June"}]),
             (11, GEN["id"], {}, [{"key": "topic", "old_value": "Everything", "new_value": "Everything that fits nowhere else, and then some more of it"}]), (999, None, {}, [])]
    out = []
    for i in range(60):
        k, target, options, changes = kinds[i % len(kinds)]
        out.append({"id": snow(600 + i * 9000), "action_type": k, "user_id": USERS[1 + i % 3]["id"], "target_id": target, "options": options, "changes": changes, **({"reason": "Spam"} if k == 22 else {})})
    past = [(22, "for spam", 40, []), (20, "", 90, []), (24, "Shouting", 3, [{"key": "communication_disabled_until", "new_value": "2026-01-01T00:00:00Z"}])]
    out += [{"id": snow(86400 * days), "action_type": k, "user_id": "1001", "target_id": "1003", "options": {}, "changes": c, "reason": why} for k, why, days, c in past]
    # More new names than fit on a page, and before them something that counts.
    out += [{"id": snow(86400 * 91 + 60 * i), "action_type": 24, "user_id": "1002", "target_id": "1004", "options": {}, "changes": [{"key": "nick", "new_value": f"Name {i}"}]} for i in range(120)]
    out.append({"id": snow(86400 * 92), "action_type": 24, "user_id": "1002", "target_id": "1003", "options": {}, "changes": past[2][3], "reason": "Long ago"})
    return out


def noted(g, kind, target, reason="", changes=(), by=None, options=None):
    """Something a moderator did goes into the log, and those who can read it hear of it."""
    e = {"id": snow(), "action_type": kind, "user_id": (by or ME)["id"], "target_id": target, **({"reason": reason} if reason else {})}
    AUDIT.insert(0, {**e, "options": options or {}, "changes": list(changes)})
    # Fluxer leaves out what is empty.
    emit("GUILD_AUDIT_LOG_ENTRY_CREATE", {"guild_id": g["id"], **e, **({"changes": list(changes)} if changes else {}), **({"options": options} if options else {})})


# Who joined since this began, by when. Fluxer finds them, but doesn't say that they came.
LATE, BEGAN = {}, time.time()
# How well that works: "fine", "old" without anyone new, "making" at first, or "broken".
LISTING = {"how": "fine"}
STRANGER = {**user(0, "wanderer"), "id": snow(86400 * 900)}


def crowd(g):
    """In a server of this size only bots are told who joins, but everyone who leaves."""
    new = {**user(0, "late_comer"), "id": snow(86400 * 400)}
    LATE[new["id"]] = time.time()
    g["members"].append({"user": new, "nick": None, "roles": [], "joined_at": iso()})
    emit("GUILD_MEMBER_REMOVE", {"guild_id": g["id"], "user": {"id": STRANGER["id"]}})


def stir(g):
    """Someone new joins, one leaves, one is banned and one only kicked. The new one is
    someone you have written with, or this wouldn't be told in a server of this size."""
    new = {**user(0, "brand_new"), "id": snow(3600)}
    emit("GUILD_MEMBER_ADD", {"guild_id": g["id"], "user": new, "nick": None, "roles": [], "joined_at": iso(), "communication_disabled_until": None})
    emit("GUILD_MEMBER_REMOVE", {"guild_id": g["id"], "user": {"id": "1007"}})
    # The three things a ban causes come in any order.
    emit("GUILD_MEMBER_REMOVE", {"guild_id": g["id"], "user": {"id": "1005"}})
    noted(g, 22, "1005", "Sold followers", by=USERS[1])
    emit("GUILD_BAN_ADD", {"guild_id": g["id"], "user": {"id": "1005"}})
    noted(g, 20, "1006", by=USERS[2])
    emit("GUILD_MEMBER_REMOVE", {"guild_id": g["id"], "user": {"id": "1006"}})


SOCKS = {}
STALE, FLAKY = set(), set()
LOG = []
# What the server settings page shows, per server.
SETUP = {}
VANITY = {}
NOTES = {"1001": "Met at the relay meet-up.\nLikes soldering."}
WEBHOOKS = []


def emit(t, d):
    with lock:
        for s in list(SOCKS.values()):
            s.event(t, d)


import mock_polls
mock_polls.setup(sys.modules[__name__])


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
        if "/emojis/" in name or "/stickers/" in name or "/a_" in name:
            return blob(r, w, h, t)
        if "avatars" in name or "/icons/" in name or name == "/files/owner":
            return crest(r, w, h)
        return landscape(r, w, h, t)
    frames = [frame(f / 16) for f in range(16 if anim else 1)]
    b = io.BytesIO()
    if opt.speed and name.startswith("/files/speed-"):
        frames[0].save(b, "GIF", save_all=True, append_images=frames[1:], duration=60, loop=0)
    elif anim:
        frames[0].save(b, "WEBP", save_all=True, append_images=frames[1:], duration=60, loop=0, quality=60)
    else:
        frames[0].save(b, "WEBP", quality=88)
    return b.getvalue()


def cropped_picture(path, field, url, shape, most):
    mime, data = url.split(";base64,", 1)
    data = base64.b64decode(data, validate=True)
    assert len(data) <= 10 * 1024 * 1024
    with Image.open(io.BytesIO(data)) as im:
        assert mime == f"data:image/{im.format.lower()}"
        w, h = im.size
        x, y = shape
        assert w <= most[0] and h <= most[1] and abs(y * w - x * h) <= max(x, y)
        LOG.append(["PICTURE", path, {"field": field, "size": [w, h], "format": im.format}])
        im.verify()


def profile_picture(path, field, url):
    if url is not None:
        shape, most = ((1, 1), (1024, 1024)) if field == "avatar" else ((17, 6), (2048, 723))
        cropped_picture(path, field, url, shape, most)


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
        if self.path.startswith("/rtc?"):
            # A voice server that never answers. tests/voice.py uses a real one.
            LOG.append(["RTC", "/rtc", sorted(parse_qs(self.path[5:]))])
            return time.sleep(60)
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
                    if files[-1][0] == "voice-message.ogg":
                        import mock_audio
                        mock_audio.recording = data
            res["_files"] = files
            return res
        if kind.startswith("application/x-www-form-urlencoded"):
            return {k: v[0] for k, v in parse_qs(raw.decode()).items()}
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
    def do_PUT(self):
        if opt.uploads and self.path.startswith("/store/"):
            import mock_uploads
            return mock_uploads.put(self)
        self.api("PUT", self.body())
    def do_DELETE(self): self.api("DELETE", self.body())

    def api(self, method, b):
        u = urlparse(self.path)
        q = {k: v[0] for k, v in parse_qs(u.query).items()}
        path = unquote(u.path)
        # A message from the other end, even while the phone is put away.
        if method == "POST" and path == "/incoming":
            dm = DMS[b.get("dm", 0)]
            msg = message(dm["id"], dm["recipients"][0], b["content"])
            self.post(msg)
            return self.out({"channel": dm["id"], "message": msg["id"], "connections": len(SOCKS)})
        if path == "/.well-known/fluxer":
            if self.headers.get("Authorization"):
                LOG.append("Token sent during discovery")
            if opt.instance == "second":
                return self.out({"api_code_version": 1, "codename": "tungsten",
                                 "endpoints": {"api": BASE + "/api", "gateway": BASE.replace("http", "ws") + "/gw",
                                               "webapp": BASE, "media": BASE, "static_cdn": BASE},
                                 "features": {"self_hosted": True, "premium_enabled": False, "discovery_enabled": False}})
            return self.out({"endpoints": {"api_public": f"{BASE}/api", "gateway": BASE.replace("http", "ws") + "/gw", "media": BASE, "webapp": BASE, "invite": "https://fluxer.example", "gift": "https://gifts.example"}, "features": {"self_hosted": False, "presigned_attachment_uploads": opt.uploads}, "limits": {"version": 2, "rules": [{"id": "default", "overrides": {"max_attachment_file_size": (110 if opt.uploads else 2) << 20, "feature_global_expressions": 1}},
                {"id": "premium", "filters": {"traits": ["premium"]}, "overrides": {"feature_per_guild_profiles": 1}}]}})
        if not path.startswith("/api/v1"):
            if self.headers.get("Authorization"):
                LOG.append("TOKEN LEAKED TO MEDIA " + path)
            if path.startswith("/releases/"):
                if self.headers.get("User-Agent") != "nyxr" or "X-Fluxer-Features" in self.headers or u.query:
                    LOG.append("unexpected update headers or query")
                LOG.append(["GET", path, {}])
                if path == "/releases/latest":
                    # The automatic check fails quietly. The manual one succeeds.
                    if LOG.count(["GET", path, {}]) == 1:
                        return self.out({}, 503)
                    return self.out({"tag_name": "v1.10.0", "draft": False, "prerelease": False,
                                     "body": "**Chat**\r\n\r\n- Keep your place when you open a thread.\r\n- Read the [guide](https://example.org/guide) or visit https://example.org/news"})
                data = gzip.compress(b"Only for the tour", mtime=0)
                if path.endswith(".sha256"):
                    data = (hashlib.sha256(data).hexdigest() + "  " + path.split("/")[-1][:-7] + "\n").encode()
                return self.out(data, kind="application/octet-stream")
            if path == "/translate_a/single":
                said = b.get("q", "")
                LOG.append(["TRANSLATE", q.get("tl"), said])
                if any(h in self.headers for h in ("Authorization", "Cookie", "X-Fluxer-Features")):
                    LOG.append("Account headers sent to the translator")
                if method != "POST" or set(b) != {"q"} or q != dict(client="gtx", sl="auto", tl=q.get("tl"), dt="t"):
                    LOG.append("Unexpected translation request")
                there, lang = TONGUES.get(said, (said, "en"))
                return self.out([[[there, said, None, None, 10]], None, lang])
            if path == "/files/redirect-target":
                LOG.append("text preview followed a redirect")
                return self.out({})
            if path == "/files/sample.redirect.txt":
                LOG.append(["GET", path, {}])
                self.send_response(302)
                self.send_header("Location", "/files/redirect-target")
                self.send_header("Content-Length", "0")
                return self.end_headers()
            if path == "/files/listing.txt":
                return self.out(b"First file line\n" + b"More text\n" * 50 + b"Last file line", kind="text/plain")
            if path.startswith(("/files/sample.", "/files/review.")):
                if path.endswith(".big.txt") or path.endswith(".hidden.txt"):
                    LOG.append("unexpected text attachment download")
                LOG.append(["GET", path, {}])
                return self.out(TEXT_FILES[path.split("/")[-1]], kind="text/plain")
            if path in ("/files/picker-refused.webp", "/files/picker-fallback.gif", "/files/picker-film.mp4"):
                LOG.append(["GET", path, q])
                if path == "/files/picker-refused.webp":
                    return self.out({"message": "no"}, 404)
            if path in ("/files/test.mp4", "/files/picker-film.mp4") and "format" not in q:
                from pathlib import Path
                data = Path(__file__).with_name("film.mp4").read_bytes()
                request = self.headers.get("Range", "")
                LOG.append(["GET", path, {"range": request}])
                if not request:
                    return self.out(data, kind="video/mp4")
                lo, hi = map(int, request.removeprefix("bytes=").split("-"))
                hi = min(hi, len(data) - 1, lo + 16383)
                self.send_response(206)
                self.send_header("Content-Type", "video/mp4")
                self.send_header("Content-Range", f"bytes {lo}-{hi}/{len(data)}")
                self.send_header("Content-Length", str(hi + 1 - lo))
                self.end_headers()
                return self.wfile.write(data[lo:hi + 1])
            if path == "/files/voice-message.ogg":
                import mock_audio
                LOG.append(["GET", path, {}])
                return self.out(mock_audio.recording, kind="audio/ogg")
            if path in ("/files/voice.wav", "/files/test.wav", "/files/long.wav"):
                import mock_audio
                LOG.append(["GET", path, {}])
                return self.out(mock_audio.file(90 if path.endswith("/long.wav") else 6), kind="audio/wav")
            if path == "/log":
                return self.out(LOG)
            if "a0" in path or path == "/files/broken":
                return self.out({"message": "no"}, 404)
            if opt.layout and path.startswith(("/banners/", "/role-icons/")):
                LOG.append(["GET", path, q])
            s = int(q.get("size", 0))
            w, h = int(q.get("w0", s or 128)), int(q.get("h0", s or 128))
            # A media proxy may send the original GIF even when asked to shrink it.
            if "width" in q and not (opt.speed and path.startswith("/files/speed-large-")):
                h = max(1, h * int(q["width"]) // w); w = int(q["width"])
            return self.out(picture(path, w, h, q.get("animated") == "true"), kind="image/webp")
        path = path[7:]
        if self.headers.get("Authorization") not in (None, opt.token, *ENDED):
            LOG.append("Foreign session at API")
        if self.headers.get("X-Fluxer-Features") != "channel_threads,polls,stage_channels,view_channel_members_permission":
            LOG.append("NO THREADS HEADER " + path)
        if path == "/auth/verify/resend":
            LOG.append([method, path, b])
            return self.out(None, 204)
        if path in ("/auth/sessions/logout", "/users/@me/sudo/email-code") or opt.devices and path == "/auth/sessions":
            import mock_devices
            with lock:
                return mock_devices.answer(self, path, b, LOG)
        if method == "DELETE" and q.get("delete_messages") == "true" and path.startswith("/channels/"):
            # Never include verification input in the mock's request log.
            if not b:
                LOG.append(["GROUP_CONFIRM", path, q])
                return self.out({"code": "SUDO_MODE_REQUIRED", "methods": {"totp": True}}, 403)
            if b != {"mfa_method": "totp", "mfa_code": "153682"}:
                return self.out({"code": "INVALID_SIGN_IN_CODE"}, 400)
            b = {}
        if re.fullmatch(r"/guilds/\d+/(delete|transfer-ownership)", path) or method == "PATCH" and "mfa_level" in (b or {}):
            # Only the owner can do these, and has to prove who they are.
            proof = {k: b.pop(k) for k in ("mfa_method", "mfa_code") if k in b}
            if not proof:
                LOG.append(["OWNER_CONFIRM", path, b])
                return self.out({"code": "SUDO_MODE_REQUIRED", "methods": {"totp": True}}, 403)
            if proof != {"mfa_method": "totp", "mfa_code": "153682"}:
                return self.out({"code": "INVALID_SIGN_IN_CODE"}, 400)
        if path.endswith("/messages/bulk-delete-mine"):
            if not b:
                LOG.append(["ERASE_CONFIRM", path, {}])
                return self.out({"code": "SUDO_MODE_REQUIRED", "methods": {"totp": True}}, 403)
            if b != {"mfa_method": "totp", "mfa_code": "153682"}:
                return self.out({"code": "INVALID_SIGN_IN_CODE"}, 400)
            b = {}
        if method != "GET":
            why = self.headers.get("X-Audit-Log-Reason")
            logged = {} if path.startswith("/auth/handoff/") else b
            LOG.append([method, path, {**(logged or {}), "!why": unquote(why)} if why else logged])
        with lock:
            return self.rest(method, path, q, b)

    def rest(self, method, path, q, b):
        if opt.uploads and method == "POST":
            import mock_uploads
            if a := mock_uploads.rest(path, b):
                return self.out(*a)
        import mock_bookmarks
        if a := mock_bookmarks.rest(method, path, q, b):
            return self.out(*a)
        if a := mock_places.rest(method, path, q, b):
            return self.out(*a)
        if m := re.fullmatch(r"/gifts/([a-z0-9-]+)", path):
            LOG.append([method, path, q])
            if m[1] == "missing":
                return self.out({"code": "UNKNOWN_GIFT_CODE"}, 404)
            return self.out({"code": m[1], "duration_type": "months", "duration_quantity": "3",
                             "created_by": USERS[1], "rules": None, "expired": m[1] == "old", "redeemed": m[1] == "used"})
        if path == "/auth/handoff/initiate":
            return self.out({"code": "WXYZ-1234", "poll_secret": "s", "expires_at": ""})
        if path.startswith("/auth/handoff/"):
            if opt.first and (status := next(first_codes, None)):
                return self.out({"status": status})
            return self.out({"status": "completed", "token": opt.token})
        if self.headers.get("Authorization") != opt.token:
            return self.out({"message": "Unauthorized"}, 401)
        if m := re.fullmatch(r"/reports/flows/(message|user|guild)(/submissions)?", path):
            if method == "POST" and m[2]:
                return self.out({"id": snow()})
            LOG.append([method, path, q])
            return self.out({
                "target_type": m[1], "surface": "in_app", "locale": "en-US", "revision_hash": "version7",
                "start_screen_id": "why", "screens": [
                    {"id": "why", "title": "What happened?", "subtitle": None, "options": [
                        {"id": "private", "label": "Someone shared private information", "outcome": {"type": "screen", "screen_id": "info"}},
                        {"id": "spam", "label": "Spam", "outcome": {"type": "submit", "reason": "spam"}},
                        {"id": "unsure", "label": "I'm not sure", "outcome": {"type": "end", "notice_id": "more"}},
                        {"id": "other", "label": "Something else", "outcome": {"type": "future"}}]},
                    {"id": "info", "title": "Private information", "subtitle": "Only include details shared without permission.",
                     "next_screen_id": "details", "options": None},
                    {"id": "details", "title": "What did they share?", "checklist": {
                        "min_checked": 1, "items": [{"id": "address", "label": "Home address", "description": None},
                                                 {"id": "phone", "label": "Phone number"}],
                        "outcome": {"type": "submit", "reason": "doxxing"}}}],
                "notices": [{"id": "more", "title": "We need more information", "body": "Report a specific message."}]})
        if a := mock_polls.rest(self, method, path, q, b):
            return self.out(*a)
        if m := re.fullmatch(r"/channels/(\d+)/call/(ring|stop-ringing)", path):
            c = next(c for c in DMS if c["id"] == m[1])
            states = [v for v in VOICE.values() if v["channel_id"] == m[1]]
            members = [u["id"] for u in c["recipients"]]
            targets = b.get("recipients", members if m[2] == "ring" else [ME["id"]])
            assert all(u in members or u == ME["id"] for u in targets)
            pending = RINGING.setdefault(m[1], set())
            (pending.update if m[2] == "ring" else pending.difference_update)(targets)
            ringing = sorted(pending)
            emit("CALL_CREATE" if ringing else "CALL_UPDATE", {"channel_id": m[1], "message_id": snow(), "region": None, "ringing": ringing, "voice_states": states})
            return self.out(b"", 204)
        if m := re.fullmatch(r"/channels/(\d+)/messages", path):
            msgs = MSGS.setdefault(m[1], [])
            if method == "GET":
                v = [x for x in msgs if int(x["id"]) < int(q.get("before", 1 << 63))]
                if "around" in q:
                    LOG.append([method, path, q])
                    i = next((i for i, x in enumerate(msgs) if x["id"] == q["around"]), 0)
                    v = msgs[max(0, i - 25):i + 25]
                if "after" in q:
                    v = [x for x in msgs if int(x["id"]) > int(q["after"])][:int(q.get("limit", 50))]
                return self.out(v[-int(q.get("limit", 50)):][::-1])
            text = b.get("content", "")
            if text == "!fail":
                return self.out({"message": "You can't post here"}, 403)
            # Refused once, taken the second time.
            if text.startswith("!flaky") and text not in FLAKY:
                FLAKY.add(text)
                return self.out({"message": "Try that again"}, 503)
            # The session ends a moment later, and resuming is refused.
            if text == "!lose":
                def lose():
                    STALE.add(1)
                    for s in list(SOCKS.values()):
                        s.close()
                threading.Timer(1.2, lose).start()
            if text == "!drop":
                for s in list(SOCKS.values()):
                    s.close()
            if text == "!missed":
                chan = m[1]
                who = next(c for c in DMS if c["id"] == chan)["recipients"][0]
                msg = message(chan, who, "", type=3, call={"participants": [who["id"]], "ended_timestamp": None})
                self.post(msg)
                def end_call():
                    msg["call"]["ended_timestamp"] = iso(0)
                    emit("MESSAGE_UPDATE", {"id": msg["id"], "channel_id": chan, "call": msg["call"]})
                    emit("CALL_DELETE", {"channel_id": chan})
                threading.Timer(.5, end_call).start()
            if text == "!callme":
                who = next(c for c in DMS if c["id"] == m[1])["recipients"][0]
                call = {"channel_id": m[1], "message_id": snow(), "region": None, "ringing": [ME["id"]]}
                threading.Timer(.2, lambda: emit("CALL_CREATE", {**call, "voice_states": [in_voice(who, m[1])]})).start()
            # The channel is put into slow mode.
            if text == "!slow":
                c = next(c for g in GUILDS for c in g["channels"] if c["id"] == m[1])
                c["rate_limit_per_user"] = 6
                threading.Timer(.2, lambda: emit("CHANNEL_UPDATE", c)).start()
            if text in ("!paragraph", "!listing"):
                body = "Start of the notes\n" + "\n".join(f"{n}. {LINES[n % len(LINES)]}" for n in range(1, 41))
                if text == "!listing":
                    body = "```py\n# Start of the listing\n" + "\n".join(f"total += {n}" for n in range(1, 41)) + "\n```"
                threading.Timer(.2, lambda: self.post(message(m[1], USERS[1], body, 0))).start()
            if text == "!gallery":
                site = "https://example.org/hike"
                card = {"type": "rich", "url": site, "title": "North ridge trail", "color": "5377640",
                        "author": {"name": "Juniper", "url": site + "/guide"}, "provider": {"name": "Trail notes", "url": site + "/notes"},
                        "fields": [{"name": k, "value": v, "inline": True} for k, v in [("Length", "14 km"), ("Ascent", "480 m"), ("Time", "4 h")]]
                                  + [{"name": "Conditions", "value": "Snow **above** the tree line."}],
                        "footer": {"text": "Field notes", "proxy_icon_url": BASE + "/files/owner"}, "timestamp": "2026-03-07T10:20:30Z"}
                cards = [card] + [{"type": "image", "url": site + "/", "image": pic("ridge" + str(i), 600, 360)} for i in range(4)]
                threading.Timer(.2, lambda: self.post(message(m[1], USERS[1], "", 0, embeds=cards))).start()
            if text == "!looks":
                threading.Timer(.2, lambda: looks(self, m[1])).start()
            if text == "!tongues":
                # Three to translate, one in English and one that hides what it says.
                lines = [*list(TONGUES)[:3], "I swear this game is so laggy today", "||mot secret||"]
                threading.Timer(.2, lambda: [self.post(message(m[1], USERS[1 + i], t)) for i, t in enumerate(lines)]).start()
            if text == "!code":
                blocks = ['rust\n// count them\nfn main() { let n: u32 = 42; println!("{n} ships"); }',
                          "py\ndef add(a, b=1.5):\n    return a + b  # sum", 'json\n{"on": true, "left": 3}']
                threading.Timer(.2, lambda: self.post(message(m[1], USERS[1], "".join(f"```{b}\n```" for b in blocks), 0))).start()
            if text == "!system":
                threading.Timer(.2, lambda: system_lines(self, m[1])).start()
            # A friend there is no conversation with yet.
            if text == "!pals":
                threading.Timer(.2, lambda: bond("1005", 1)).start()
            if text == "!befriend":
                threading.Timer(.2, lambda: bond("1003", 3)).start()
            if text == "!film":
                site = lambda host, kind: {"type": "video", "title": f"A film from {host}", "url": f"https://{host}/watch", "thumbnail": pic("dunes", 320, 180),
                                           "video": {**pic("film.mp4", 320, 180, kind), "url": f"https://{host}/film.mp4"}}
                embeds = [site("films.example", "video/mp4"), site("tube.example", "text/html")]
                threading.Timer(.2, lambda: self.post(message(m[1], USERS[1], "", embeds=embeds))).start()
            if text == "!invite":
                part(ME, m[1], False, "2026-01-01T00:00:00Z")
            if text == "!hands":
                # Someone in the audience wants to speak, and someone else does already.
                for u in USERS[2:4]:
                    emit("VOICE_STATE_UPDATE", in_voice(u, m[1], live(m[1])["guild_id"]))
                part(USERS[2], m[1], True, "2026-01-01T00:00:00Z")
                part(USERS[3], m[1], False)
            if text == "!watchme":
                v = next(v for v in VOICE.values() if v["user_id"] == ME["id"] and v["self_stream"])
                key = f"{v['guild_id'] or 'dm'}:{v['channel_id']}:{v['connection_id']}"
                emit("VOICE_STATE_UPDATE", in_voice(USERS[1], v["channel_id"], v["guild_id"], viewer_stream_keys=[key]))
            if text in ("!pause", "!raid", "!open"):
                # Fluxer or a moderator stops new people from coming, and someone lets them in again.
                p = G0["properties"]
                p["features"] = [f for f in p["features"] if f not in ("INVITES_DISABLED", "RAID_DETECTED")]
                p["features"] += {"!pause": ["INVITES_DISABLED"], "!raid": ["INVITES_DISABLED", "RAID_DETECTED"], "!open": []}[text]
                p["mfa_level"] = 0 if text == "!open" else 1
                emit("GUILD_UPDATE", {"id": G0["id"], **p})
            if text in ("!unproven", "!proven"):
                emit("USER_UPDATE", {**ME, "mfa_enabled": text == "!proven", "verification_need": "confirm_email" if text == "!unproven" else None,
                                     "email_bounced": False, "account_limited": False})
            if text == "!cameras":
                for i in [1, 2, 3, 5]:
                    emit("VOICE_STATE_UPDATE", in_voice(USERS[i], LOUNGE["id"], G0["id"], self_video=True, self_stream=i == 3))
            if text.startswith("!live "):
                # How many of them share now, all in the Lounge.
                for i, u in enumerate([USERS[1], USERS[2], USERS[3], USERS[5], *CROWD[:12]][:int(text[6:])]):
                    emit("VOICE_STATE_UPDATE", in_voice(u, LOUNGE["id"], G0["id"], self_stream=True, self_mute=i % 5 == 1, member={"user": u, "nick": None, "roles": [], "joined_at": iso()}))
            if text == "!streams":
                for i in [1, 2, 3, 5]:
                    emit("VOICE_STATE_UPDATE", in_voice(USERS[i], LOUNGE["id"], G0["id"], self_stream=True))
            if text == "!devices":
                # Mira comes with a phone, Jonas shares from his second device, and we are there elsewhere too.
                for u, conn, kw in [(USERS[1], "bison-rudd-9pm0", {"is_mobile": True, "self_mute": True, "self_deaf": True}),
                                    (USERS[3], "panga-census-3tse", {"self_mute": True}), (ME, "heron-attic-7kq2", {}), (ME, "tulip-ferry-1xzd", {"is_mobile": True})]:
                    emit("VOICE_STATE_UPDATE", in_voice(u, LOUNGE["id"], G0["id"], conn, **kw))
            if text == "!return":
                # Someone loses their connection, comes back with the same app and leaves. Nobody says that the old one is gone.
                for conn, chan in [("lost-one", LOUNGE["id"]), ("back-one", LOUNGE["id"]), ("back-one", None)]:
                    emit("VOICE_STATE_UPDATE", in_voice(USERS[5], chan, G0["id"], conn, session_id="s-returns"))
            if text == "!bustle":
                # Two people come to the Lounge at once, and leave again.
                for i, (u, chan) in enumerate([(4, LOUNGE["id"]), (5, LOUNGE["id"]), (4, None), (5, None)]):
                    threading.Timer([.2, .25, 1.4, 1.45][i], lambda u=u, chan=chan: emit("VOICE_STATE_UPDATE", in_voice(USERS[u], chan, G0["id"], mute=False))).start()
            if text in ("!hush", "!unhush", "!out"):
                v = next(v for v in VOICE.values() if v["user_id"] == ME["id"])
                to = {"!hush": {"mute": True}, "!unhush": {"mute": False}, "!out": {}}[text]
                emit("VOICE_STATE_UPDATE", in_voice(ME, None if text == "!out" else v["channel_id"], v["guild_id"], v["connection_id"], **to))
            if opt.speed and text == "!burst":
                for i in range(500):
                    self.post(message(m[1], USERS[1 + i % 7], f"Relay update number {i + 1}"))
            if text == "!pings":
                for i in range(3):
                    threading.Timer(.8 + .1 * i, lambda: self.post(message(m[1], USERS[1], "hey <@1000>", mentions=[ME]))).start()
            # Two people write directly, one of them twice.
            if text == "!dms":
                for i, (d, s) in enumerate([(1, "are you there?"), (2, "the cable is in"), (2, "come and look")]):
                    x = message(DMS[d]["id"], DMS[d]["recipients"][0], s, 0)
                    threading.Timer(.2 + .1 * i, lambda x=x: self.post(x)).start()
            # One of the roles of this account.
            if text == "!role":
                role = next(x for g in GUILDS if any(c["id"] == m[1] for c in g["channels"]) for x in g["members"] if x["user"] is ME)["roles"][0]
                threading.Timer(.2, lambda: self.post(message(m[1], USERS[1], f"<@&{role}> the relay is down again, and this message is long enough that it takes more than one line in a window of this size", mention_roles=[role]))).start()
            if text == "!both":
                url = f"{BASE}/files/listing.txt"
                a = dict(id="45678901234567", filename="listing.txt", url=url, proxy_url=url, size=530, content_type="text/plain")
                body = "```py\n# Start of code\n" + "pass\n" * 20 + "# End of code\n```"
                self.post(message(m[1], USERS[1], body, attachments=[a]))
            if text == "!review":
                url = f"{BASE}/files/review.md"
                a = dict(id="45678901234999", filename="review.md", url=url, proxy_url=url, size=len(TEXT_FILES["review.md"]),
                         content_type="text/markdown", expires_at="2099-12-27T12:00:00.000Z")
                self.post(message(m[1], USERS[1], "", attachments=[a]))
            if text == "!text-files":
                for name, data in TEXT_FILES.items():
                    if name == "review.md":
                        continue
                    url = f"{BASE}/files/{name}"
                    a = dict(id=snow(), filename=name, url=url, proxy_url=url, size=len(data),
                             content_type="application/octet-stream", flags=8 if "hidden" in name else 0)
                    self.post(message(m[1], USERS[1], "", attachments=[a]))
            if text == "!movie":
                clip = dict(pic("test.mp4", 640, 360, "video/mp4"), id=snow(), filename="test.mp4", size=37865)
                self.post(message(m[1], USERS[1], "Test card", attachments=[clip]))
            if text == "!clips":
                # GIFs that are films: a file, and links whose thumbnail is the film or a still.
                clip = lambda flags=0: pic("test.mp4", 320, 180, "video/mp4", flags)
                self.post(message(m[1], USERS[1], "", attachments=[dict(clip(32), id=snow(), filename="clip.mp4", size=37865)]))
                for still in (clip(), pic("still.png", 320, 180)):
                    url = "https://static.klipy.com/clip.mp4"
                    self.post(message(m[1], USERS[1], url, embeds=[{"type": "gifv", "url": url, "thumbnail": still, "video": clip()}]))
            if text == "!long-audio":
                url = f"{BASE}/files/long.wav"
                a = dict(id=snow(), filename="long.wav", url=url, proxy_url=url, size=1440044,
                         content_type="audio/wav", duration="90")
                self.post(message(m[1], USERS[1], "", attachments=[a]))
            if text == "!audio":
                import mock_audio
                for item in mock_audio.messages(BASE, snow, message, m[1], USERS):
                    self.post(item)
            if text == "!crowd":
                threading.Timer(.2, lambda: crowd(next(g for g in GUILDS if any(c["id"] == m[1] for c in g["channels"])))).start()
            if text.startswith("!list "):
                LISTING["how"] = text[6:]
            # Fluxer writes that someone joined, a moment after it happened.
            if text == "!greet":
                new = {**user(0, "newcomer"), "id": snow(86400 * 500)}
                LATE[new["id"]] = time.time() - 1
                next(g for g in GUILDS if any(c["id"] == m[1] for c in g["channels"]))["members"].append({"user": new, "nick": None, "roles": [], "joined_at": iso()})
                threading.Timer(.2, lambda: self.post(message(m[1], new, "", type=7))).start()
            # Someone deletes a message that was just written, and one nobody here has seen.
            if text == "!erase":
                g = next(g for g in GUILDS if any(c["id"] == m[1] for c in g["channels"]))
                spam = message(m[1], USERS[3], "Cheap followers here")
                def erase(old=snow(86400)):
                    noted(g, 72, old, by=USERS[2], options={"channel_id": m[1]})
                    MSGS[m[1]].remove(spam)
                    emit("MESSAGE_DELETE", {"channel_id": m[1], "id": spam["id"]})
                    noted(g, 72, spam["id"], by=USERS[1], options={"channel_id": m[1]})
                threading.Timer(.2, lambda: self.post(spam)).start()
                threading.Timer(.6, erase).start()
            if text == "!expire":
                ENDED.append(opt.token)
                opt.token += "-again"
                for s in list(SOCKS.values()):
                    with s.wl:
                        s.wfile.write(b"\x88\x02" + struct.pack(">H", 4004))
                    s.close()
                SOCKS.clear()
                return self.out({"code": "UNAUTHORIZED"}, 401)
            if text == "!stir":
                threading.Timer(.2, lambda: stir(next(g for g in GUILDS if any(c["id"] == m[1] for c in g["channels"])))).start()
            if text == "!everyone":
                c = next(c for g in GUILDS for c in g["channels"] if c["id"] == m[1])
                c["permission_overwrites"] = [{"id": c["guild_id"], "type": 0, "allow": str(1 << 11 | 1 << 15 | 1 << 38), "deny": "0"}]
                emit("CHANNEL_UPDATE", c)
            if text == "!links":
                threading.Timer(.2, lambda: self.post(message(m[1], USERS[1], links(), 0))).start()
            if text == "!welcome":
                # A bot names people without the list of them.
                self.post(message(m[1], USERS[4], f"Welcome <@{LONER['id']}>, say hi to <@{STRANGERS[1]['id']}> and <@{NOBODY}>", 0))
            if text == "!soon":
                # By then the client uses another account.
                threading.Timer(3, lambda: self.post(message(m[1], USERS[1], "hey <@1000>, a word for later", mentions=[ME]))).start()
            if text == "!ping":
                threading.Timer(.2, lambda: self.post(message(m[1], USERS[1], "hey <@1000>", mentions=[ME]))).start()
            x = message(m[1], ME, text, nonce=b.get("nonce"))
            for i, (name, n) in enumerate(b.get("_files", [])):
                if b.get("flags") == 8192:
                    import mock_audio
                    x["flags"] = 8192
                    x["attachments"].append(mock_audio.received(BASE, snow, b))
                    continue
                said = next((a for a in b.get("attachments", []) if a["id"] == i), {})
                kept = {k: said[k] for k in ("description", "flags") if k in said}
                x["attachments"].append({"id": snow(), "filename": name, "size": n, **pic(name, 640, 360), **kept})
            for sid in b.get("sticker_ids", []):
                x["stickers"] += [s for g in GUILDS for s in g["stickers"] if s["id"] == str(sid)]
            if (r := b.get("message_reference")) and r.get("type") == 1:
                assert not text and not b.get("_files")
                source = next(y for y in MSGS[r["channel_id"]] if y["id"] == r["message_id"])
                x["message_reference"] = r
                x["message_snapshots"] = [{k: source[k] for k in ("content", "attachments", "embeds", "stickers", "type", "timestamp") if k in source}]
            elif r:
                x["type"] = 19
                x["referenced_message"] = next((y for y in msgs if y["id"] == str(r["message_id"])), None)
            if text.startswith("https://klipy.com/gifs/"):
                g = next((g for g in GIFS if g["url"] == text), GIFS[0])
                t = next(iter(g["media"].values()))
                x["embeds"] = [{"type": "gifv", "url": text, "thumbnail": {"url": t["src"], "proxy_url": t["src"], "width": t["width"], "height": t["height"], "content_type": "image/webp", "flags": 32}}]
            self.post(x)
            return self.out(x)
        if m := re.fullmatch(r"/channels/(\d+)/messages/(\d+)", path):
            msgs = MSGS[m[1]]
            x = next((x for x in msgs if x["id"] == m[2]), None)
            if not x:
                return self.out({"code": "UNKNOWN_MESSAGE", "message": "Unknown message"}, 404)
            if method == "GET" and q.get("with_saved") == "true":
                return self.out({"saved": False, **x})
            if method == "GET":
                LOG.append([method, path, q])
                return self.out(x)
            if method == "DELETE":
                msgs.remove(x)
                emit("MESSAGE_DELETE", {"channel_id": m[1], "id": m[2]})
                return self.out(b"", 204)
            if method == "PATCH" and set(b) == {"flags"}:
                x["flags"] = b["flags"]
                emit("MESSAGE_UPDATE", {"channel_id": m[1], "id": m[2], "flags": x["flags"]})
                return self.out(x)
            if method == "PATCH" and "!fail" in b["content"]:
                return self.out({"message": "You can't say that"}, 403)
            if method == "PATCH":
                x["content"] = b["content"]
                x["edited_timestamp"] = "2026-01-01T00:00:00Z"
                emit("MESSAGE_UPDATE", x)
            return self.out(x)
        if m := re.fullmatch(r"/(emojis|stickers)/(\d+)/source", path):
            return self.out({"id": "77", "name": "Lantern Society", "icon": None, "features": ["DISCOVERABLE"]} if m[2] == "5999" else {"message": "Not found"}, 200 if m[2] == "5999" else 404)
        if path == "/channels/messages/bulk":
            LOG.append([method, path, b])
            return self.out({"channels": [{"channel_id": r["channel_id"], "messages": [x for x in MSGS.get(r["channel_id"], []) if int(x["id"]) > int(r.get("after", 0))][:r["limit"]][::-1]} for r in b["requests"]]})
        if m := re.fullmatch(r"/channels/(\d+)/messages/(\d+)/crosspost", path):
            x = next(y for y in MSGS[m[1]] if y["id"] == m[2])
            x["flags"] |= 1
            emit("MESSAGE_UPDATE", x)
            LOG.append([method, path, b])
            return self.out(x)
        if m := re.fullmatch(r"/(?:channels|users/@me/guilds)/(\d+)/messages/bulk-delete-mine", path):
            for cid in [m[1]] if m[1] in MSGS else [c["id"] for g in GUILDS if g["id"] == m[1] for c in g["channels"] if c["id"] in MSGS]:
                gone = [x["id"] for x in MSGS[cid] if x["author"]["id"] == ME["id"]]
                MSGS[cid][:] = [x for x in MSGS[cid] if x["id"] not in gone]
                if gone:
                    emit("MESSAGE_DELETE_BULK", {"channel_id": cid, "ids": gone})
            return self.out(b"", 202)
        if m := re.fullmatch(r"/channels/(\d+)/messages/(\d+)/reactions", path):
            next(y for y in MSGS[m[1]] if y["id"] == m[2])["reactions"].clear()
            LOG.append([method, path, b])
            emit("MESSAGE_REACTION_REMOVE_ALL", {"channel_id": m[1], "message_id": m[2]})
            return self.out(b"", 204)
        if (m := re.fullmatch(r"/channels/(\d+)/messages/(\d+)/reactions/([^/]+)", path)) and method == "DELETE":
            x = next(y for y in MSGS[m[1]] if y["id"] == m[2])
            name, _, eid = m[3].partition(":")
            r = next(r for r in x["reactions"] if (r["emoji"]["id"] or "") == eid and r["emoji"]["name"] == name)
            x["reactions"].remove(r)
            LOG.append([method, path, b])
            emit("MESSAGE_REACTION_REMOVE_EMOJI", {"channel_id": m[1], "message_id": m[2], "emoji": r["emoji"]})
            return self.out(b"", 204)
        if m := re.fullmatch(r"/channels/(\d+)/messages/(\d+)/reactions/([^/]+)(/@me)?", path):
            if not any(x["id"] == m[2] for x in MSGS.get(m[1], [])):
                LOG.append(f"NOT IN THIS CHANNEL {method} {path}")
            name, _, eid = m[3].partition(":")
            x = next((x for x in MSGS[m[1]] if x["id"] == m[2]), None)
            if not x:
                return self.out({"message": "Unknown message"}, 404)
            emoji = {"id": eid or None, "name": name}
            reactions = x["reactions"]
            r = next((r for r in reactions if r["emoji"]["id"] == emoji["id"] and (eid or r["emoji"]["name"] == name)), None)
            if not m[4]:
                LOG.append([method, path, q])
                # The last reaction can disappear while the tooltip is loading.
                if r is None:
                    return self.out([])
                who = ([ME] if r["me"] else []) + USERS[1:]
                LOG.append(["REACTORS", path, {"me": r["me"], "count": r["count"]}])
                return self.out(who[:min(r["count"], int(q.get("limit", 25)))])
            # Both the gateway and the next GET must see this change.
            add = method == "PUT"
            if add != bool(r and r["me"]):
                if r is None:
                    r = {"emoji": emoji, "me": False, "count": 0}
                    reactions.append(r)
                r["me"] = add
                r["count"] += 1 if add else -1
                if not r["count"]:
                    reactions.remove(r)
                emit("MESSAGE_REACTION_" + ("ADD" if add else "REMOVE"), {"channel_id": m[1], "message_id": m[2], "user_id": ME["id"], "emoji": emoji})
            return self.out(b"", 204)
        if m := re.fullmatch(r"/channels/(\d+)/messages/(\d+)/ack", path):
            READ.setdefault(m[1], {"id": m[1]}).update(last_message_id=m[2], mention_count=0)
            emit("MESSAGE_ACK", {"channel_id": m[1], "message_id": m[2], "mention_count": 0})
            return self.out(b"", 204)
        if path in ("/gifs/trending", "/gifs/search"):
            return self.out([g for g in GIFS if q.get("q", "") in g["title"]])
        if path == "/users/@me/favorites/search":
            LOG.append([method, path, q])
            words = q["q"].casefold().split()
            def matches(f):
                text = " ".join([f["name"], f.get("alt_text") or "", *f.get("tags", [])]).casefold()
                return all(word in text for word in words)
            return self.out({"items": [f for f in FAVS if matches(f)], "next_cursor": None})
        if path == "/users/@me/favorites":
            if method == "GET":
                return self.out({"items": FAVS, "next_cursor": None})
            s = b["source"]
            g = next((g for g in GIFS if g["url"] == s.get("url")), GIFS[0])
            f = fav_gif(g)
            if s["type"] in ("embed", "attachment"):
                m = next(m for m in MSGS[s["channel_id"]] if m["id"] == s["message_id"])
                if s["type"] == "embed":
                    e = m["embeds"][s["embed_index"]]
                    t = e.get("thumbnail") or e["image"]
                    # The server finds out by itself where a GIF is from.
                    s = {**s, "provider": "klipy", "slug": e["url"].rsplit("/", 1)[1]} if "klipy.com" in e["url"] else s
                    f.update(name="posted", url=e["url"], media={})
                else:
                    t = next(a for a in m["attachments"] if a["id"] == s["attachment_id"])
                    f.update(name=t["filename"], kind="image", url=t["url"], media={}, is_gifv=False)
                f.update(proxy_url=t["proxy_url"], width=t["width"], height=t["height"], content_type=t["content_type"])
            f["source"] = {"url": None, "provider": None, "slug": None, **s}
            FAVS.insert(0, f)
            emit("FAVORITE_ITEM_CREATE", {"item": f, "version": snow()})
            return self.out(FAVS[0])
        if m := re.fullmatch(r"/users/@me/favorites/(\d+)", path):
            if method == "PATCH":
                f = next((f for f in FAVS if f["id"] == m[1]), None)
                if f is None:
                    return self.out({"message": "Favourite not found"}, 404)
                if b.get("name") == "reserved name":
                    return self.out({"message": "That name is reserved"}, 400)
                f.update({k: b[k] for k in ("name", "alt_text", "tags") if k in b})
                emit("FAVORITE_ITEM_UPDATE", {"item": f, "version": snow()})
                return self.out(f)
            FAVS[:] = [f for f in FAVS if f["id"] != m[1]]
            emit("FAVORITE_ITEM_DELETE", {"item_ids": [m[1]], "version": snow()})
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
                        profile_picture(path, k, v)
                        v = v and f"new{k}"
                    (ME if k in ("avatar", "global_name") else MINE)[k] = v
                emit("USER_UPDATE", {**ME, **MINE, "email": "you@example.org"})
            return self.out({**ME, **MINE, "email": "you@example.org"})
        if m := re.fullmatch(r"/users/(\d+)", path):
            LOG.append(["GET", path, q])
            u = next((u for u in [STRANGER, LONER, *USERS] if u["id"] == m[1]), None)
            return self.out(u) if u else self.out({"code": "UNKNOWN_USER", "message": "Unknown user"}, 404)
        if m := re.fullmatch(r"/streams/(\w+:\d+:.+)/preview", path):
            # Mira's stream has a picture, Theo's has none yet and that of Sasha is encrypted.
            if method == "POST":
                photo = base64.b64decode(b["thumbnail"])
                fine = photo[:2] == b"\xff\xd8" and b["content_type"] == "image/jpeg" and b["channel_id"] == m[1].split(":")[1]
                LOG.append(["POST", path, "a picture" if fine else "not a picture"])
                return self.out(None, 204)
            conn = m[1].split(":", 2)[2]
            if method == "DELETE":
                # Fluxer only lets someone do that who is still there.
                there = VOICE.get(conn, {}).get("channel_id") == m[1].split(":")[1]
                LOG.append(["DELETE", path, "removed" if there else "refused"])
                return self.out(None, 204) if there else self.out({"code": "ACCESS_DENIED", "message": "Access denied"}, 403)
            LOG.append([method, path, q])
            if conn == "c1002":
                return self.out({"code": "UNKNOWN_STREAM", "message": "Unknown stream"}, 404)
            return self.out(b"FXSP" + bytes(80) if conn == "c1005" else picture("/previews/" + conn, 640, 360, False), kind="image/jpeg")
        if m := re.fullmatch(r"/users/(\d+)/profile", path):
            u = next((u for u in USERS if u["id"] == m[1]), None)
            if not u:
                return self.out({"message": "Unknown user"}, 404)
            if u is ME:
                gid = q.get("guild_id")
                there = next((x for g in GUILDS if g["id"] == gid for x in g["members"] if x["user"] is u), None)
                return self.out({"user": u, "user_profile": MINE, "timezone_offset": None, "guild_member": there, "guild_member_profile": THERE.get(gid)})
            # Long enough to see the card before and after.
            time.sleep(.15)
            return self.out({"user": u, "user_profile": {"bio": "Keeps the **relay** running. Ask me about <#%s> or https://example.org" % RELAY["id"], "pronouns": "they/them",
                "banner": "b1" if int(m[1]) % 2 else None, "accent_color": 0x3355aa}, "guild_member": next((x for g in GUILDS if g["id"] == q.get("guild_id") for x in g["members"] if x["user"] is u), None),
                "guild_member_profile": None, "profile_badges": [{"key": "x", "label": "Staff"}], "mutual_friends": [USERS[2], USERS[3]],
                "mutual_guilds": [{"id": g["id"], "nick": "Relay keeper" if g is G0 else None} for g in GUILDS],
                "connected_accounts": [{"id": "1", "type": "domain", "name": "example.org", "verified": True, "url": "https://example.org"}, {"id": "2", "type": "bluesky", "name": "relay.example", "verified": True, "url": None}], "timezone_offset": 540})
        if path == "/users/@me/channels":
            u = next(u for u in USERS + [VISITOR] if u["id"] == b["recipient_id"])
            c = {"id": snow(), "type": 1, "recipients": [u], "last_message_id": None}
            DMS.append(c)
            MSGS[c["id"]] = []
            return self.out(c)
        if a := self.bonds(method, path, b):
            return self.out(*a)
        if m := re.fullmatch(r"/guilds/(\d+)/audit-logs", path):
            LOG.append([method, path, q])
            v = [e for e in AUDIT if q.get("action_type") in (None, str(e["action_type"])) and q.get("user_id") in (None, e["user_id"])]
            v = [e for e in v if int(e["id"]) < int(q.get("before", 1 << 63))][:int(q["limit"])]
            return self.out({"audit_log_entries": v, "users": USERS, "webhooks": []})
        if a := self.threads(method, path, q, b):
            return self.out(*a)
        if m := re.fullmatch(r"/users/@me/notes/(\d+)", path):
            if b["note"]:
                NOTES[m[1]] = b["note"]
            else:
                NOTES.pop(m[1], None)
            emit("USER_NOTE_UPDATE", {"id": m[1], "note": b["note"] or ""})
            return self.out(b"", 204)
        if method == "POST" and path == "/users/@me/profile-badges/preview":
            badges = [("partner", "Partner"), ("custom:81", "Night watch"), ("bug_hunter", "Bug hunter")]
            return self.out({"own_badges": [{"key": k, "label": label, "hidden": k in MINE["hidden_profile_badges"]} for k, label in badges]})
        if method == "GET" and path == "/users/@me/connections":
            LOG.append([method, path, {"remaining": len(LINKED_ACCOUNTS)}])
            return self.out(LINKED_ACCOUNTS)
        if path.startswith("/users/@me/connections/"):
            for account in LINKED_ACCOUNTS:
                if path == "/users/@me/connections/{type}/{id}".format(**account):
                    if method == "PATCH":
                        account.update(b)
                    elif method == "DELETE":
                        LINKED_ACCOUNTS.remove(account)
                    return self.out(b"", 204)
            return self.out({}, 404)
        if method == "GET" and path == "/oauth2/@me/authorizations":
            LOG.append([method, path, {"remaining": len(GRANTS)}])
            return self.out(GRANTS)
        if method == "POST" and path == "/oauth2/@me/authorizations/revoke":
            GRANTS[:] = [g for g in GRANTS if str(g["application"]["id"]) not in b["application_ids"]]
            return self.out(b"", 204)
        if path == "/auth/sessions":
            def seen_on(browser, os, city, ip, days, current=False):
                return {"id_hash": f"h{days}", "client_info": {"platform": None, "os": os, "browser": browser, "device": "desktop", "location": {"city": city, "region": None, "country": "Norway"}},
                        "masked_ip": ip, "approx_last_used_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() - days * 86400)), "current": current}
            old = seen_on("Firefox", "Windows", "Bergen", "93.184.x.x", 9)
            return self.out([old, seen_on("nyxr", "Linux", "Oslo", "10.20.x.x", 0, True), {"id_hash": "h1", "client_info": None, "masked_ip": None, "approx_last_used_at": None, "current": False}])
        if a := self.guild_setup(method, path, b):
            return self.out(*a)
        if a := self.webhooks(method, path, b):
            return self.out(*a)
        if a := self.admin(method, path, b):
            return self.out(*a)
        if path == "/search/messages":
            chans = [c for g in GUILDS if g["id"] == b.get("context_guild_id") for c in g["channels"]] or [{"id": b["context_channel_id"]}]
            ids = b.get("channel_ids") or [c["id"] for c in chans]
            v = [x for c in ids for x in MSGS.get(c, []) if b.get("content", "").lower() in x["content"].lower()
                 and ("author_id" not in b or x["author"]["id"] in b["author_id"]) and ("image" not in b.get("has", []) or x["attachments"])]
            v.sort(key=lambda x: int(x["id"]), reverse=b.get("sort_order") != "asc")
            if opt.first:
                LOG.append(["RESULT", path, len(v)])
            n = b["page"] * 25
            # Fluxer says which message an answer is to, but not what that one says.
            hits = [{**x} for x in v[n - 25:n]]
            for x in hits:
                r = x.pop("referenced_message", None)
                if x["type"] == 19:
                    x["message_reference"] = {"type": 0, "channel_id": x["channel_id"], "message_id": r["id"] if r else "5"}
            return self.out({"messages": hits, "channels": [], "total": len(v), "hits_per_page": 25, "page": b["page"]})
        if path == "/read-states/ack":
            return self.out({"read_states": []})
        if m := re.fullmatch(r"/users/@me/guilds/(\d+|@me)/settings", path):
            # Like Fluxer, what a change does not name stays, and everything comes back.
            gid = None if m[1] == "@me" else m[1]
            was = next((x for x in QUIET if x["guild_id"] == gid), None)
            if not was:
                was = {"guild_id": gid, "message_notifications": 3, "muted": False, "mute_config": None, "suppress_everyone": False, "suppress_roles": False, "channel_overrides": None}
                QUIET.append(was)
            was.update(b)
            emit("USER_GUILD_SETTINGS_UPDATE", was)
            return self.out(was)
        if path.endswith("/typing") or path == "/gifs/register-share":
            return self.out(b"", 204)
        if path == "/auth/logout":
            # The first time it takes too long. The account can't be signed in to again then.
            if ME.get("claimed", True) and not opt.name:
                ME["claimed"] = False
                time.sleep(7)
            return self.out(b"", 204)
        LOG.append(f"UNKNOWN ROUTE {method} {path}")
        self.out({"message": "Unknown route"}, 404)

    def bonds(self, method, path, b):
        """Friends, requests and blocks."""
        m = re.fullmatch(r"/users/@me/relationships(?:/(\d+))?", path)
        if not m:
            return None
        if not m[1]:
            u = next((u for u in USERS + CROWD if (u["username"], u["discriminator"]) == (b.get("username"), b.get("discriminator"))), None)
            return (bond(u["id"], 4),) if u else ({"message": "Nobody has that name"}, 400)
        old = BONDS.get(m[1], {}).get("type")
        if method == "DELETE":
            BONDS.pop(m[1])
            emit("RELATIONSHIP_REMOVE", {"id": m[1]})
            return b"", 204
        if method == "PATCH":
            assert old == 1
            BONDS[m[1]].update(b)
            emit("RELATIONSHIP_UPDATE", BONDS[m[1]])
            return (BONDS[m[1]],)
        if method == "POST":
            assert old is None
            return (bond(m[1], 4),)
        if b["type"] == 2:
            return (bond(m[1], 2),)
        assert old == 3
        return (bond(m[1], 1),)

    def join(self, t, on=True):
        if on:
            JOINED.setdefault(t["id"], {"flags": 0, "muted": False})
        else:
            JOINED.pop(t["id"], None)
        emit("THREAD_MEMBERS_UPDATE", {"id": t["id"], "guild_id": t["guild_id"], "member_count": 2, **(
            {"added_members": [{"id": t["id"], "user_id": "1000", **JOINED[t["id"]]}]} if on else {"removed_member_ids": ["1000"]})})

    def threads(self, method, path, q, b):
        """Threads and forums, by the rules of the real server where they matter."""
        if m := re.fullmatch(r"/channels/(\d+)(?:/messages/(\d+))?/threads", path):
            c = next(c for g in GUILDS for c in g["channels"] if c["id"] == m[1])
            if not 1 <= len(b.get("name", "")) <= 100:
                return {"message": "Bad name"}, 400
            if c["type"] == 15:
                if not b["message"].get("content") and not b.get("_files") or c["flags"] & 16 and not b.get("applied_tags"):
                    return {"message": "A post needs text and a tag"}, 400
                t = thread(c, b["name"], ME, [(ME, b["message"]["content"])], tags=b.get("applied_tags", []))
                for name, n in b.get("_files", []):
                    MSGS[t["id"]][0]["attachments"].append({"id": snow(), "filename": name, "size": n, **pic(name, 640, 360)})
            elif m[2]:
                src = next(x for x in MSGS[c["id"]] if x["id"] == m[2])
                t = thread(c, b["name"], ME, [(ME, "")], tid=m[2])
                MSGS[t["id"]][0].update(type=21, referenced_message=src)
                src["thread"] = t
                emit("MESSAGE_UPDATE", src)
            else:
                assert b["type"] in (11, 12)
                t = thread(c, b["name"], ME, [], kind=b["type"])
                self.post(message(c["id"], ME, b["name"], type=18, message_reference={"channel_id": t["id"], "guild_id": c["guild_id"]}))
            emit("THREAD_CREATE", {**t, "newly_created": True})
            self.join(t)
            return seen(t), 201
        if m := re.fullmatch(r"/channels/(\d+)/(users/@me/)?threads/archived/(public|private)", path):
            v = [t for t in THREADS if t["parent_id"] == m[1] and t["thread_metadata"]["archived"] and (t["type"] == 12) == (m[3] == "private")]
            v.sort(key=lambda t: t["thread_metadata"]["archive_timestamp"], reverse=True)
            if "before" in q:
                v = [t for t in v if t["thread_metadata"]["archive_timestamp"] < q["before"]]
            n = int(q["limit"])
            return (threads_page(v[:n], len(v) > n, True),)
        if m := re.fullmatch(r"/channels/(\d+)/threads/search", path):
            v = [t for t in THREADS if t["parent_id"] == m[1] and q.get("name", "").lower() in t["name"].lower() and (not q.get("tag") or q["tag"] in t["applied_tags"])]
            n = int(q["offset"])
            LOG.append(["GET", path, q])
            return (threads_page(v[n:n + 25], len(v) > n + 25, True),)
        if m := re.fullmatch(r"/channels/(\d+)/post-data", path):
            return ({"threads": {i: {"owner": None, "first_message": MSGS[i][0]} for i in b["thread_ids"]}},)
        if m := re.fullmatch(r"/channels/(\d+)/tags(?:/(\d+))?", path):
            tag = next((t for t in TAGS if t["id"] == m[2]), None)
            if method == "DELETE":
                TAGS.remove(tag)
            elif tag:
                tag.update(b)
            else:
                TAGS.append({"id": snow(), "moderated": False, "emoji_id": None, "emoji_name": None, **b})
            emit("CHANNEL_UPDATE", FORUM)
            return (FORUM,)
        m = re.fullmatch(r"/channels/(\d+)(/thread-members/@me(/settings)?)?", path)
        t = m and next((t for t in THREADS if t["id"] == m[1]), None)
        if not t:
            return None
        if m[3]:
            JOINED[t["id"]].update({k: v for k, v in b.items() if k in ("flags", "muted")})
            emit("THREAD_MEMBER_UPDATE", {"id": t["id"], "user_id": "1000", "guild_id": t["guild_id"], **JOINED[t["id"]]})
        elif m[2]:
            if t["thread_metadata"]["archived"]:
                return {"message": "This thread is archived"}, 400
            self.join(t, method == "PUT")
        elif method == "GET":
            return (seen(t),)
        elif method == "DELETE":
            THREADS.remove(t)
            emit("THREAD_DELETE", {k: t[k] for k in ("id", "guild_id", "parent_id", "type")})
        else:
            meta = t["thread_metadata"]
            if meta["archived"] and b.get("archived") is not False:
                return {"message": "This thread is archived"}, 400
            for k, v in b.items():
                (meta if k in ("archived", "locked", "auto_archive_duration") else t)[k] = v
            meta["archive_timestamp"] = iso()
            emit("THREAD_UPDATE", t)
            return (seen(t),)
        return b"", 204

    def guild_setup(self, method, path, b):
        """A server's own settings and stickers."""
        if m := re.fullmatch(r"/guilds/(\d+)/self-assignable-roles", path):
            assert method == "PUT" and len(b["sections"]) <= 10
            sections = [{**s, "id": s.get("id", str(3100 + i))} for i, s in enumerate(b["sections"])]
            assert all(1 <= len(s["roles"]) <= 25 for s in sections)
            SETUP.setdefault(m[1], {})["self_assignable_role_sections"] = sections
            return (sections,)
        m = re.fullmatch(r"/guilds/(\d+)(/vanity-url|/stickers(?:/(\d+))?)?", path)
        if not m or (method != "GET" and not m[2]):
            if m and method == "PATCH":
                for k, v in b.items():
                    if k in ("icon", "banner", "splash", "embed_splash") and v:
                        shape, most = ((1, 1), (1024, 1024)) if k == "icon" else ((16, 9), (2048, 1152))
                        cropped_picture(path, k, v, shape, most)
                        v = "picture"
                    if k != "name":
                        SETUP.setdefault(m[1], {})[k] = v
            return None
        g = next(g for g in GUILDS if g["id"] == m[1])
        if not m[2]:
            return (whole(g),)
        if m[2] == "/vanity-url":
            if method == "PATCH":
                VANITY[g["id"]] = b["code"]
            return ({"code": VANITY.get(g["id"]), "uses": 0},)
        if not m[3] and method == "POST":
            g["stickers"].append({"id": snow(7), "name": b["name"], "tags": b["tags"], "animated": False})
            return (g["stickers"][-1],)
        if not m[3]:
            return ([{"description": "", "tags": ["wave", "hello"] if i == 0 else [], "user": USERS[1] if i == 1 else ME, **s} for i, s in enumerate(g["stickers"])],)
        s = next(s for s in g["stickers"] if s["id"] == m[3])
        if method == "DELETE":
            g["stickers"].remove(s)
            return b"", 204
        s.update(b)
        return (s,)

    def webhooks(self, method, path, b):
        """Addresses that post into a channel. The token must never be printed."""
        def made(cid, name):
            gid = next(g["id"] for g in GUILDS for c in g["channels"] if c["id"] == cid)
            w = {"id": snow(len(WEBHOOKS)), "guild_id": gid, "channel_id": cid, "name": name, "avatar": None,
                 "type": 1, "token": f"s3cr3t-{len(WEBHOOKS)}", "user": ME}
            WEBHOOKS.append(w)
            return w
        if m := re.fullmatch(r"/channels/(\d+)/followers", path):
            assert method == "POST"
            target = b["webhook_channel_id"]
            assert any(c["id"] == target and c["type"] == 0 for c in G0["channels"])
            assert any(c["id"] == m[1] and c["type"] == 5 for c in G0["channels"])
            w = made(target, "Night Relay news")
            w.update(type=2, token=None)
            return ({"channel_id": m[1], "webhook_id": w["id"]},)
        if not WEBHOOKS and GUILDS:
            made(next(c["id"] for c in GUILDS[0]["channels"] if c["name"] == "general"), "Trail reports")
        if m := re.fullmatch(r"/(guilds|channels)/(\d+)/webhooks", path):
            if method == "POST":
                return (made(m[2], b["name"]),)
            key = "guild_id" if m[1] == "guilds" else "channel_id"
            return ([w for w in WEBHOOKS if w[key] == m[2]],)
        if m := re.fullmatch(r"/webhooks/(\d+)", path):
            w = next(w for w in WEBHOOKS if w["id"] == m[1])
            if method == "DELETE":
                WEBHOOKS.remove(w)
                return b"", 204
            w.update({k: v for k, v in b.items() if k != "avatar"})
            if "avatar" in b:
                w["avatar"] = "picked" if b["avatar"] else None
            return (w,)

    def admin(self, method, path, b):
        """Server settings: applies a change and tells everyone about it."""
        if m := re.fullmatch(r"/channels/(\d+)/messages/pins", path):
            return ({"items": [{"message": x, "pinned_at": "2026-01-01T00:00:00Z"} for x in MSGS[m[1]] if x.get("pinned")], "has_more": False},)
        if m := re.fullmatch(r"/channels/(\d+)/messages/bulk-delete", path):
            MSGS[m[1]] = [x for x in MSGS[m[1]] if x["id"] not in b["message_ids"]]
            emit("MESSAGE_DELETE_BULK", {"channel_id": m[1], "ids": b["message_ids"]})
            return b"", 204
        if m := re.fullmatch(r"/channels/(\d+)/pins/(\d+)", path):
            x = next(x for x in MSGS[m[1]] if x["id"] == m[2])
            x["pinned"] = method == "PUT"
            emit("MESSAGE_UPDATE", x)
            return b"", 204
        if m := re.fullmatch(r"/channels/(\d+)/rtc-regions", path):
            return ([{"id": "north", "name": "North Coast", "emoji": ""}, {"id": "south", "name": "South Harbour", "emoji": ""}],)
        if (m := re.fullmatch(r"/channels/(\d+)/invites", path)) and method == "GET":
            return ([i for i in INVITES if i["channel"]["id"] == m[1]],)
        if m := re.fullmatch(r"/channels/(\d+)/invites", path):
            INVITES.append({"code": f"relay{len(INVITES)}", "inviter": ME, "channel": {"id": m[1], "name": "general", "type": 0}, "uses": 0, "max_uses": 0, "expires_at": "2026-12-31T12:00:00.000Z"})
            return (INVITES[-1],)
        if m := re.fullmatch(r"/invites/(\w+)", path):
            INVITES[:] = [i for i in INVITES if i["code"] != m[1]]
            return b"", 204
        if m := re.fullmatch(r"/channels/(\d+)", path):
            c = next((c for g in GUILDS for c in g["channels"] if c["id"] == m[1]), None)
            if not c:
                return {"message": "Unknown channel"}, 404
            if method == "GET":
                return (c,)
            if method == "DELETE":
                next(g for g in GUILDS if g["id"] == c["guild_id"])["channels"].remove(c)
                emit("CHANNEL_DELETE", c)
                return b"", 204
            rules = b.get("permission_overwrites", [])
            assert all(not int(o["allow"]) & int(o["deny"]) and o["type"] in (0, 1) for o in rules)
            assert len({o["id"] for o in rules}) == len(rules)
            c.update(b)
            emit("CHANNEL_UPDATE", c)
            return (c,)
        if m := re.fullmatch(r"/channels/(\d+)/permissions/(\d+)", path):
            c = next(c for g in GUILDS for c in g["channels"] if c["id"] == m[1])
            c["permission_overwrites"] = [o for o in c.get("permission_overwrites", []) if o["id"] != m[2]]
            if method == "PUT":
                assert not int(b["allow"]) & int(b["deny"])
                c["permission_overwrites"].append({"id": m[2], **b})
            emit("CHANNEL_UPDATE", c)
            return b"", 204
        if m := re.fullmatch(r"/guilds/\d+/voice-states/(@me|\d+)", path):
            u, chan = ME if m[1] == "@me" else next(u for u in USERS if u["id"] == m[1]), b["channel_id"]
            now = next(v for v in VOICE.values() if v["user_id"] == u["id"] and v["channel_id"] == chan)
            invited, runs = not now["suppress"] and now["request_to_speak_timestamp"], live(chan)["guild_id"] == G0["id"]
            if b.get("suppress") is False and u is not ME:
                part(u, chan, False, "2026-01-01T00:00:00Z")
            elif b.get("suppress") is False and not invited and not runs:
                LOG.append("SPOKE WITHOUT BEING ASKED")
            elif t := b.get("request_to_speak_timestamp"):
                if chan not in STAGES:
                    LOG.append("HAND RAISED BEFORE THE STAGE BEGAN")
                part(u, chan, True, t)
            else:
                part(u, chan, not (b.get("suppress") is False or invited and "suppress" not in b))
            return b"", 204
        if m := re.fullmatch(r"/stage-instances(?:/(\d+))?", path):
            chan = m[1] or b["channel_id"]
            if method == "DELETE":
                was = live(chan)
                STAGES.pop(chan)
                emit("STAGE_INSTANCE_DELETE", was)
                for v in [v for v in VOICE.values() if v["channel_id"] == chan]:
                    part(next(u for u in USERS if u["id"] == v["user_id"]), chan, True)
                return b"", 204
            STAGES[chan] = b["topic"]
            emit("STAGE_INSTANCE_CREATE" if method == "POST" else "STAGE_INSTANCE_UPDATE", live(chan))
            if method == "POST" and any(v["user_id"] == ME["id"] and v["channel_id"] == chan for v in VOICE.values()):
                part(ME, chan, False)
            return (live(chan),)
        if (m := re.fullmatch(r"/guilds/(\d+)/channels", path)) and method == "PATCH":
            self.reorder(next(g for g in GUILDS if g["id"] == m[1])["channels"], b[0])
            emit("CHANNEL_UPDATE_BULK", {"guild_id": m[1], "channels": next(g for g in GUILDS if g["id"] == m[1])["channels"]})
            return b"", 204
        if (m := re.fullmatch(r"/guilds/(\d+)/roles", path)) and method == "PATCH":
            g = next(g for g in GUILDS if g["id"] == m[1])
            for r in g["roles"]:
                r["position"] = next((x["position"] for x in b if x["id"] == r["id"]), r["position"])
            emit("GUILD_ROLE_UPDATE_BULK", {"guild_id": m[1], "roles": g["roles"]})
            return b"", 204
        m = re.fullmatch(r"/guilds/(\d+)(?:/([\w-]+)(?:/(@?[\w-]+)(?:/roles/(\d+))?)?)?", path)
        if not m:
            return None
        g = next(g for g in GUILDS if g["id"] == m[1])
        kind, i, rid = m[2], m[3], m[4]
        if not kind:
            g["properties"].update({k: SETUP.get(g["id"], {}).get(k, v) for k, v in b.items()})
            emit("GUILD_UPDATE", {"id": g["id"], **g["properties"]})
            return (whole(g),)
        elif kind == "delete":
            GUILDS.remove(g)
            emit("GUILD_DELETE", {"id": g["id"]})
        elif kind == "transfer-ownership":
            assert any(x["user"]["id"] == b["new_owner_id"] for x in g["members"])
            g["properties"]["owner_id"] = b["new_owner_id"]
            emit("GUILD_UPDATE", {"id": g["id"], **g["properties"]})
            return (whole(g),)
        elif kind == "invites":
            return (INVITES,)
        elif kind == "bans":
            if method == "GET":
                return (BANS,)
            BANS[:] = [x for x in BANS if x["user"]["id"] != i]
            why = unquote(self.headers.get("X-Audit-Log-Reason", ""))
            emit("GUILD_BAN_ADD" if method == "PUT" else "GUILD_BAN_REMOVE", {"guild_id": g["id"], "user": {"id": i}})
            noted(g, 22 if method == "PUT" else 23, i, why)
            if method == "PUT":
                u = next((x["user"] for x in g["members"] if x["user"]["id"] == i), None) or next((u for u in USERS if u["id"] == i), {**user(0, "stranger"), "id": i})
                last = b.get("ban_duration_seconds") or 0
                BANS.append({"user": u, "reason": b.get("reason"), "moderator_id": ME["id"], "banned_at": iso(), "expires_at": iso(-last) if last else None})
                if u in RAID:
                    g["members"] = [x for x in g["members"] if x["user"] is not u]
                    emit("GUILD_MEMBER_REMOVE", {"guild_id": g["id"], "user": u})
        elif kind == "members-search":
            return search_members(g, b)
        elif kind == "channels":
            c = channel(g["id"], b["name"], b["type"], b.get("parent_id"), 9)
            home = next((x for x in g["channels"] if x["id"] == b.get("parent_id")), {})
            # Without permissions of its own it takes those of its category.
            c.update({"permission_overwrites": home.get("permission_overwrites", []), **b})
            g["channels"].append(c)
            MSGS[c["id"]] = []
            emit("CHANNEL_CREATE", c)
            return (c,)
        elif kind == "roles" and i == "member-counts":
            return ({r["id"]: sum(r["id"] in x["roles"] for x in g["members"]) for r in g["roles"] if r["id"] != g["id"]},)
        elif kind == "roles":
            if method == "GET":
                return (g["roles"],)
            r = next((r for r in g["roles"] if r["id"] == i), None)
            if method == "DELETE":
                g["roles"].remove(r)
                emit("GUILD_ROLE_DELETE", {"guild_id": g["id"], "role_id": i})
                return b"", 204
            if not r:
                r = {"id": snow(), "color": 0, "position": 1, "permissions": "0", "hoist": False, "mentionable": False}
                g["roles"].append(r)
            if source := b.pop("icon_source_role_id", None):
                b["icon"] = next(x for x in g["roles"] if x["id"] == source)["icon"]
            if (b.get("icon") or "").startswith("data:"):
                b["icon"] = "operator"
            r.update(b)
            emit("GUILD_ROLE_UPDATE", {"guild_id": g["id"], "role": r})
            return (r,)
        elif kind == "emojis":
            if method == "GET":
                return ([{**e, "user": ME} for e in g["emojis"]],)
            if method == "POST":
                assert b["image"].startswith("data:image/png;base64,")
                e = {"id": snow(), "name": b["name"], "animated": False}
                g["emojis"].append(e)
            else:
                e = next(e for e in g["emojis"] if e["id"] == i)
                g["emojis"].remove(e) if method == "DELETE" else e.update(b)
            emit("GUILD_EMOJIS_UPDATE", {"guild_id": g["id"], "emojis": g["emojis"]})
        elif kind == "members":
            x = next((x for x in g["members"] if x["user"]["id"] == (ME["id"] if i == "@me" else i)), None)
            if not x:
                return {"code": "UNKNOWN_MEMBER", "message": "Unknown member"}, 404
            if method == "GET":
                return (x,)
            if rid:
                x["roles"] = [r for r in x["roles"] if r != rid] + ([rid] if method == "PUT" else [])
            elif method == "PATCH" and i == "@me":
                for k, v in b.items():
                    if k == "nick":
                        x["nick"] = v
                    elif k == "avatar":
                        profile_picture(path, k, v)
                        x["avatar"] = "own" if v else None
                    else:
                        if k == "banner":
                            profile_picture(path, k, v)
                        THERE.setdefault(g["id"], {})[k] = ("b1" if v else None) if k == "banner" else v
            elif method == "PATCH" and "channel_id" in b:
                emit("VOICE_STATE_UPDATE", in_voice(x["user"], b["channel_id"], g["id"]))
                return b"", 204
            elif method == "PATCH":
                x.update(b)
                why = unquote(self.headers.get("X-Audit-Log-Reason", ""))
                noted(g, 24, i, why, [{"key": k, "old_value": None, "new_value": v} for k, v in b.items()])
            emit("GUILD_MEMBER_UPDATE", {"guild_id": g["id"], **x})
        return b"", 204

    def reorder(self, chans, op):
        """Puts a channel behind another one in a category, like the real server."""
        rank = lambda c: {2: 1, 4: 2}.get(c["type"], 0)
        c = next(c for c in chans if c["id"] == op["id"])
        root = sorted((x for x in chans if not x["parent_id"]), key=lambda x: (x["position"], int(x["id"])))
        order = []
        for r in root:
            order += [r, *sorted((x for x in chans if x["parent_id"] == r["id"]), key=lambda x: (rank(x), x["position"], int(x["id"])))]
        block = [x for x in order if x is c or x["parent_id"] == c["id"]]
        rest = [x for x in order if x not in block]
        c["parent_id"], at = op["parent_id"], 0
        if p := op["preceding_sibling_id"]:
            i = next(i for i, x in enumerate(rest) if x["id"] == p)
            assert rest[i]["parent_id"] == c["parent_id"], "the channel before it is somewhere else"
            at = i + 1
            while rest[i]["type"] == 4 and at < len(rest) and rest[at]["parent_id"] == p:
                at += 1
        elif c["parent_id"]:
            at = next(i for i, x in enumerate(rest) if x["id"] == c["parent_id"]) + 1
        rest[at:at] = block
        for i, x in enumerate(rest):
            x["position"] = i
        inside = [rank(x) for x in rest if x["parent_id"] == c["parent_id"] and c["parent_id"]]
        assert inside == sorted(inside), "voice above text"

    def post(self, m):
        with lock:
            MSGS[m["channel_id"]].append(m)
            for c in [c for g in GUILDS for c in g["channels"]] + DMS + THREADS:
                if c["id"] == m["channel_id"]:
                    assert c["type"] != 15, "forums take no messages"
                    c["last_message_id"] = m["id"]
                    m["guild_id"] = c.get("guild_id")
                    if c in THREADS:
                        c["message_count"] += 1
                        if c["thread_metadata"]["archived"]:
                            c["thread_metadata"]["archived"] = False
                            emit("THREAD_UPDATE", c)
                        if m["author"] is ME and c["id"] not in JOINED:
                            self.join(c)
        emit("MESSAGE_CREATE", m)
        if m["content"] == "anyone there" and m["author"] is ME:
            gid = next(g["id"] for g in GUILDS for c in g["channels"] if c["id"] == m["channel_id"])
            for u in STRANGERS:
                t = {"channel_id": m["channel_id"], "guild_id": gid, "user_id": u["id"], "timestamp": int(time.time())}
                if u is STRANGERS[0]:
                    t["member"] = next(x for x in G0["members"] if x["user"] is u)
                emit("TYPING_START", t)
            other = next(c["id"] for c in G0["channels"] if c["name"] == "general")
            for c, i in ((other, 1), (other, 2), (DMS[0]["id"], 1)):
                emit("TYPING_START", {"channel_id": c, "user_id": USERS[i]["id"], "timestamp": int(time.time())})
            # What a large server that isn't open sends every half a minute.
            emit("PASSIVE_UPDATES", {"guild_id": GUILDS[2]["id"], "channels": {next(c["id"] for c in GUILDS[2]["channels"] if c["name"] == "off-topic"): snow()}})
        if m["content"] == "reset soon" and m["author"] is ME:
            SETTINGS.update(status_resets_at=iso(-1), status_resets_to="idle")
            emit("USER_SETTINGS_UPDATE", SETTINGS)
        if m["content"] == "new friend" and m["author"] is ME:
            bond(VISITOR["id"], 1)
        if m["content"] == "any answer" and m["author"] is ME:
            for i, t in enumerate(["The first answer", "And one more"]):
                threading.Timer(.6 + .2 * i, lambda t=t: self.post(message(m["channel_id"], USERS[2], t, 0))).start()

    # ---- gateway ----

    def gateway(self):
        if opt.instance and urlparse(self.path).path != "/gw":
            LOG.append("Wrong gateway path")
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
        if f["op"] in (2, 6) and f["d"].get("token") != opt.token:
            if f["d"].get("token") not in ENDED:
                LOG.append("Foreign session at gateway")
            return self.close()
        LOG.append(["WS", f["op"], "identify" if f["op"] in (2, 6) else f["d"]])
        if f["op"] == 1:
            self.frame({"op": 11})
        elif f["op"] == 6 and STALE:
            STALE.clear()
            self.frame({"op": 9, "d": False})
        elif f["op"] in (2, 6):
            with lock:
                SOCKS[id(self)] = self
                if f["op"] == 6:
                    self.seq = f["d"]["seq"]
                    return self.frame({"op": 0, "t": "RESUMED", "s": self.seq, "d": {}})
                if not f["d"].get("flags", 0) & 4:
                    LOG.append("NO THREADS FLAG")
                self.ignored = f["d"].get("ignored_events", ())
                heard = [t for t in ("GUILD_AUDIT_LOG_ENTRY_CREATE", "GUILD_BAN_ADD", "GUILD_BAN_REMOVE", "GUILD_MEMBER_ADD") if t not in self.ignored]
                LOG.append(["HEARS", "/gateway", heard])
                if not f["d"].get("flags", 0) & 16:
                    LOG.append("NO STAGES FLAG")
                guilds = [{**g, "threads": [seen(t) for t in THREADS if t["guild_id"] == g["id"] and t["id"] in JOINED and not t["thread_metadata"]["archived"]]} if "threads" in g else g for g in GUILDS]
                # Like Fluxer, only this account's own memberships and the people it knows.
                guilds = [{**g, "voice_states": [v for v in VOICE.values() if v["guild_id"] == g["id"]],
                           "stage_instances": [live(c) for c in STAGES if live(c)["guild_id"] == g["id"]], "stage_counts": [counts(c) for c in STAGES if live(c)["guild_id"] == g["id"]]} for g in guilds]
                guilds = [{**g, "members": [{**m, "user": {"id": ME["id"]}} for m in g["members"] if m["user"] is ME]} for g in guilds]
                known = {u["id"]: u for u in [ME, *[u for c in DMS for u in c["recipients"]], *[r["user"] for r in BONDS.values()]]}
                self.event("READY", {"session_id": "s1", "user": ME, "guilds": guilds, "private_channels": DMS, "users": list(known.values()),
                                     "relationships": [{k: v for k, v in r.items() if k != "user"} for r in BONDS.values()],
                                     "presences": [{"user": {"id": "1002"}, "status": "idle", "custom_status": {"text": "soldering"}}], "read_states": list(READ.values()),
                                     "user_settings": SETTINGS, "user_guild_settings": QUIET, "notes": NOTES})
        elif f["op"] == 4:
            self.voice(f["d"])
        elif f["op"] == 8:
            g = next(g for g in GUILDS if g["id"] == f["d"]["guild_id"])
            self.asks = [t for t in getattr(self, "asks", []) if time.time() - t < 10] + [time.time()]
            # The first is lost, as any is when there are too many.
            if len(self.asks) > 12:
                LOG.append("TOO MANY MEMBER REQUESTS")
            if opt.lose and not hasattr(self, "lost"):
                self.lost = True
                return
            ids, q = f["d"].get("user_ids"), f["d"].get("query", "").lower()
            found = [m for m in g["members"] if (m["user"]["id"] in ids if ids else m["user"]["username"].lower().startswith(q))]
            self.event("GUILD_MEMBERS_CHUNK", {"guild_id": g["id"], "members": found, "chunk_index": 0, "chunk_count": 1, "nonce": f["d"].get("nonce")})
        elif f["op"] == 15:
            LOG.append(["COUNTS", "/gateway", f["d"]])
            self.event("GUILD_COUNTS_UPDATE", {"counts": [{"guild_id": g, "member_count": 1284, "online_count": 97} for g in f["d"]["guild_ids"]]})
        elif f["op"] == 14:
            for gid, sub in f["d"]["subscriptions"].items():
                for cid, ranges in sub.get("stage_audience", {}).items():
                    if ranges:
                        self.event("STAGE_AUDIENCE_LIST_UPDATE", audience(gid, cid, ranges))
                if sub.get("threads"):
                    v = [t for t in THREADS if t["guild_id"] == gid and not t["thread_metadata"]["archived"]]
                    self.event("THREAD_LIST_SYNC", {"guild_id": gid, **threads_page(v)})
                for uid in sub.get("members", []):
                    # Nothing comes about someone who isn't here.
                    if status := {"1003": "idle", "1007": "dnd"}.get(uid):
                        self.event("PRESENCE_UPDATE", {"guild_id": gid, "user": {"id": uid}, "status": status, "custom_status": None, "mobile": False, "afk": False})
                for tid in sub.get("thread_member_lists", []):
                    v = [{"id": tid, "user_id": x["member"]["user"]["id"], "flags": 0, "member": x["member"], "presence": x["member"]["presence"]}
                         for x in (listed(USERS[0]), listed(USERS[1], doing="on the mast"), listed(USERS[5], "offline"))]
                    self.event("THREAD_MEMBER_LIST_UPDATE", {"guild_id": gid, "thread_id": tid, "members": v})
                for cid, ranges in sub.get("member_list_channels", {}).items():
                    if ranges:
                        self.members(gid, cid, ranges)

    def voice(self, d):
        gid, chan, conn = d.get("guild_id"), d["channel_id"], d.get("connection_id")
        if not chan:
            if conn in VOICE:
                emit("VOICE_STATE_UPDATE", in_voice(ME, None, gid, conn))
                was = [c["id"] for c in DMS if not any(v["channel_id"] == c["id"] for v in VOICE.values())]
                for c in was if not gid else []:
                    emit("CALL_DELETE", {"channel_id": c})
            return
        if conn not in VOICE and any(v["channel_id"] == chan and v["user_id"] == ME["id"] and v["connection_id"] != conn for v in VOICE.values()):
            LOG.append("JOINED TWICE")
        moved = conn not in VOICE or VOICE[conn]["channel_id"] != chan
        old, conn = conn, conn or f"x{len(LOG)}"
        if next((c for g in GUILDS for c in g["channels"] if c["id"] == chan and g is GUILDS[2]), None):
            return self.frame({"op": 12, "d": {"code": "VOICE_CHANNEL_FULL", "message": "Voice channel is full"}})
        if moved and FULL.pop(chan, None):
            return self.event("VOICE_JOIN_QUEUED", {"guild_id": gid, "channel_id": chan, "retry_after_ms": 700})
        # Whoever walks over gets a new connection, once the old one has ended.
        if moved and old in VOICE and gid:
            emit("VOICE_STATE_UPDATE", in_voice(ME, None, gid, old))
            conn = f"x{len(LOG)}"
        emit("VOICE_STATE_UPDATE", in_voice(ME, chan, gid, conn, self_mute=d["self_mute"], self_deaf=d["self_deaf"], self_stream=d["self_stream"], self_video=d["self_video"]))
        if moved:
            if is_stage(chan):
                self.event("STAGE_COUNTS_UPDATE", counts(chan))
            url = opt.voice[0] if opt.voice else BASE.replace("http", "ws")
            t = token(f"user_1000_{conn}", chan) if opt.voice else "t"
            self.event("VOICE_SERVER_UPDATE", {"token": t, "endpoint": url, "connection_id": conn, "channel_id": chan, **({"guild_id": gid} if gid else {}), "e2ee_key": "the-room-key"})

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
        # What the client asked not to get, it does not get.
        if t in getattr(self, "ignored", ()):
            return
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
        if not isinstance(sys.exc_info()[1], OSError):
            super().handle_error(request, client_address)


if opt.faults:
    import mock_network
    H = mock_network.handler(sys.modules[__name__])
if opt.speed:
    import speed
    speed.setup(sys.modules[__name__])

AUDIT = audit()
if opt.first:
    first_codes = iter(("denied", "expired"))
    GUILDS, BONDS, READ, DMS, MSGS = [], {}, {}, DMS[:1], {}
    DMS[0]["last_message_id"] = None
    SETTINGS["synced_preferences"] = ""
print("ready", flush=True)
S(("127.0.0.1", opt.port), H).serve_forever()
