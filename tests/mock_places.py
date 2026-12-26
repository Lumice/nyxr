"""The fake server's side of getting around: the inbox, invites, new servers, groups, discovery."""
import re
import sys

S = sys.modules["__main__"]
_mentions = None
_pinned = []
_closed = {}


def mentions():
    """Newest first: the two real ones, and one of each other kind."""
    global _mentions
    if _mentions is None:
        here = [m for v in S.MSGS.values() for m in v if any(u["id"] == S.ME["id"] for u in m["mentions"])]
        relay = next(c for c in S.GUILDS[0]["channels"] if c["name"] == "relay")
        other = next(c for c in S.GUILDS[2]["channels"] if c["name"] == "general")
        here += [S.message(relay["id"], S.USERS[3], "@everyone the mast comes down for paint on Friday", 2400, mention_everyone=True),
                 S.message(other["id"], S.USERS[2], f"<@&{S.GUILDS[2]['roles'][0]['id']}> who has the spare key?", 5200, mention_roles=[S.GUILDS[2]["roles"][0]["id"]]),
                 S.message(S.DMS[0]["id"], S.USERS[1], "<@1000> the long one: " + "I went up and checked every clamp on the way, twice. " * 6, 9000, mentions=[S.ME])]
        _mentions = sorted(here, key=lambda m: -int(m["id"]))
    return _mentions


def new_guild(name, icon=None, gid=None):
    """A server with one channel, which this account has just got into."""
    gid = gid or S.snow()
    chan = S.channel(gid, "general")
    S.MSGS[chan["id"]] = []
    g = {"id": gid, "properties": {"name": name, "icon": icon, "owner_id": S.ME["id"]}, "channels": [chan], "joined_at": S.iso(), "emojis": [], "stickers": [],
         "roles": [{"id": gid, "name": "@everyone", "color": 0, "position": 0, "permissions": "70368745245760"}],
         "members": [{"user": S.ME, "nick": None, "avatar": None, "joined_at": S.iso(), "roles": []}]}
    S.GUILDS.append(g)
    S.emit("GUILD_CREATE", g)
    return g


MOSS = "900001"
PUBLIC = [{"id": str(910000 + i), "name": f"{a} {b}", "icon": f"d{i}" if i % 3 else None, "description": "Notes from the field, and the odd photo.\nEveryone welcome." if i % 4 else None,
           "primary_language": "en-US" if i % 2 else "et", "custom_tags": ["art & games"] if i % 2 else ["outdoors"],
           "member_count": 900 - i * 17, "online_count": 80 + i} for i, (a, b) in enumerate((a, b) for b in ["Radio", "Gardens", "Cartography"]
           for a in ["Moss", "Ridge", "Harbour", "Lantern", "Quiet", "Copper", "Juniper", "Drift", "North", "Ember"])]


def invite(code):
    if code == "moss":
        return {"code": code, "type": 0, "guild": {"id": MOSS, "name": "Moss Radio", "icon": "moss"}, "channel": {"id": "900002", "name": "general", "type": 0},
                "member_count": 214, "presence_count": 37}
    if code == "relay":
        g = S.GUILDS[0]
        return {"code": code, "type": 0, "guild": {"id": g["id"], "name": g["properties"]["name"], "icon": g["properties"]["icon"]},
                "channel": {"id": S.GEN["id"], "name": "general", "type": 0}, "member_count": 10, "presence_count": 4}
    if code == "trip":
        return {"code": code, "type": 1, "channel": {"id": S.DMS[3]["id"], "type": 3, "recipients": [{"username": u["username"]} for u in S.DMS[3]["recipients"]]}, "member_count": 4}
    return None


def groups(method, path, b):
    """Direct messages and groups."""
    if m := re.fullmatch(r"/channels/(\d+)/invites", path):
        c = next((c for c in S.DMS if c["id"] == m[1] and c["type"] == 3), None)
        if c and method == "POST":
            assert b == {"max_age": 86400}
            i = {"code": "daypass", "type": 1, "inviter": S.ME, "channel": c, "uses": 0, "max_uses": 0,
                 "expires_at": "2027-01-01T14:00:00Z"}
            S.INVITES.append(i)
            return i, 200
        if c and method == "GET":
            assert c["owner_id"] == S.ME["id"]
            S.LOG.append([method, path, {}])
            return [i for i in S.INVITES if i["channel"]["id"] == c["id"]], 200
    if m := re.fullmatch(r"/users/@me/channels/(\d+)/pin", path):
        assert any(c["id"] == m[1] and c["type"] in (1, 3) for c in S.DMS)
        if method == "PUT":
            _pinned.append(m[1])
        else:
            assert method == "DELETE"
            _pinned.remove(m[1])
        S.emit("USER_PINNED_DMS_UPDATE", list(_pinned))
        return b"", 204
    if path == "/users/@me/channels" and b.get("recipient_id") in _closed:
        c = _closed.pop(b["recipient_id"])
        S.DMS.append(c)
        return c, 200
    if path == "/users/@me/channels" and "recipients" in b:
        c = {"id": S.snow(), "type": 3, "name": None, "icon": None, "owner_id": S.ME["id"], "last_message_id": None,
             "recipients": [u for u in S.USERS if u["id"] in b["recipients"]]}
        S.DMS.append(c)
        S.MSGS[c["id"]] = []
        return c, 200
    m = re.fullmatch(r"/channels/(\d+)(?:/recipients/(\d+))?", path)
    c = m and next((c for c in S.DMS if c["id"] == m[1]), None)
    if not c:
        return None
    if m[2]:
        u = next(u for u in S.USERS if u["id"] == m[2])
        c["recipients"] = [x for x in c["recipients"] if x is not u] + ([u] if method == "PUT" else [])
        S.emit("CHANNEL_RECIPIENT_" + ("ADD" if method == "PUT" else "REMOVE"), {"channel_id": m[1], "user": u})
    elif method == "PATCH":
        b = dict(b)  # the log keeps what was sent
        assert b.pop("type") == 3
        if b.get("icon"):
            assert b["icon"].startswith("data:image/png;base64,")
            b["icon"] = "group"
        c.update(b)
        S.emit("CHANNEL_UPDATE", c)
        return c, 200
    elif method == "DELETE":
        S.DMS.remove(c)
        if c["type"] == 1:
            _closed[c["recipients"][0]["id"]] = c
        if c["id"] in _pinned:
            _pinned.remove(c["id"])
        S.emit("CHANNEL_DELETE", {"id": c["id"], "type": c["type"]})
    else:
        return c, 200
    return b"", 204


def rest(method, path, q, b):
    """An answer as (body, status), or None where the route isn't ours."""
    if method == "POST" and path.endswith("/messages") and b.get("content") == "!folders":
        # All but the first server are sorted: one stands alone, two share a folder.
        ids = [g["id"] for g in S.GUILDS]
        folder = lambda i, name, color, v: {"id": i, "name": name, "color": color, "flags": 0, "icon": "star", "guild_ids": v}
        S.SETTINGS["guild_folders"] = [folder(-1, None, 0, ids[1:2]), folder(7, "Work", 0x55aa88, ids[2:4])]
        S.emit("USER_SETTINGS_UPDATE", S.SETTINGS)
    if (m := re.fullmatch(r"/invites/([\w-]+)", path)) and method != "DELETE":
        if method == "GET":
            S.LOG.append([method, path, q])
        i = invite(m[1])
        if not i:
            return {"message": "Unknown Invite"}, 404
        if method == "POST":
            assert m[1] == "moss"
            new_guild("Moss Radio", "moss", gid=MOSS)
        return i, 200
    if path == "/guilds" and method == "POST":
        assert b.get("icon", "data:image/png;base64,").startswith("data:image/png;base64,")
        g = new_guild(b["name"], "mine" if b.get("icon") else None)
        return {"id": g["id"], **g["properties"]}, 200
    if path == "/discovery/categories":
        S.LOG.append([method, path, q])
        return [{"id": "0", "name": "Gaming"}, {"id": 1, "name": "Music"}, {"id": 4, "name": "Science & Technology"}], 200
    if path == "/discovery/guilds":
        S.LOG.append([method, path, q])
        v = [g for g in PUBLIC if q.get("query", "").lower() in g["name"].lower()]
        if "category" in q:
            v = [g for g in v if str([0, 1, 4][(int(g["id"]) - 910000) // 10]) == q["category"]]
        if "language" in q:
            v = [g for g in v if g["primary_language"] == q["language"]]
        if "tag" in q:
            v = [g for g in v if q["tag"] in g["custom_tags"]]
        if q.get("sort_by") == "online_count":
            v.sort(key=lambda g: -g["online_count"])
        a = int(q["offset"])
        return {"guilds": v[a:a + int(q["limit"])], "total": len(v)}, 200
    if m := re.fullmatch(r"/discovery/guilds/(\d+)/join", path):
        new_guild(next(g for g in PUBLIC if g["id"] == m[1])["name"], gid=m[1])
        return b"", 204
    if method == "DELETE" and any(path == f"/channels/{c['id']}" and c["type"] == 3 for c in S.DMS):
        S.LOG.append(["GROUP_LEAVE", path, q])
    if r := groups(method, path, b):
        return r
    if path == "/users/@me/mentions":
        S.LOG.append([method, path, q])
        on = lambda k: q.get(k, "true") == "true"
        v = [m for m in mentions() if int(m["id"]) < int(q.get("before", 1 << 63))
             and (on("everyone") or not m["mention_everyone"]) and (on("roles") or not m.get("mention_roles"))
             and (on("guilds") or any(c["id"] == m["channel_id"] for g in S.GUILDS if g["id"] == q.get("guild_id") for c in g["channels"]))]
        return v[:int(q.get("limit", 25))], 200
    if path == "/users/@me/mentions/read":
        assert 0 < len(b["message_ids"]) <= 100
        mentions()[:] = [m for m in mentions() if m["id"] not in b["message_ids"]]
        return b"", 204
    if m := re.fullmatch(r"/users/@me/mentions/(\d+)", path):
        mentions()[:] = [x for x in mentions() if x["id"] != m[1]]
        S.emit("RECENT_MENTION_DELETE", {"message_id": m[1]})
        return b"", 204
    return None
