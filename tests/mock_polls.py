"""Polls for mock_server.py: a few to start with in the last server's "antennas",
votes, voters, ending and posting.

Messages with special text trigger things: "!votes" makes two others vote on
every open poll of the channel, "!soon" posts a poll that closes in seconds.
"""
import re, threading, time

M = None
POLLS = {}
ME = "1000"
SEND_POLLS = 1 << 49


def view(p, broadcast=False):
    """What Fluxer says about a poll, to the viewer or in events to everyone."""
    ended = p["final"] or p["ends"] <= time.time()
    mine = [a for a, v in p["votes"].items() if ME in v]
    visible = ended or p["shows"] == 0 or (p["shows"] == 1 and bool(mine) and not broadcast)
    results = {"is_finalized": p["final"], "total_votes": sum(len(v) for v in p["votes"].values())}
    if visible:
        results["answer_counts"] = [{"id": a, "count": len(v), **({} if broadcast else {"me_voted": ME in v})}
                                    for a, v in p["votes"].items() if v]
    elif not broadcast:
        results["me_answer_ids"] = mine
    return {"question": {"text": p["q"]}, "answers": [{"answer_id": a, "poll_media": media} for a, media in p["answers"].items()],
            "expiry": M.iso(time.time() - p["ends"]), "allow_multiselect": p["multi"], "anonymous_voting": p["anon"],
            "moderators_see_votes": p.get("mods", False), "results_visibility": p["shows"], "layout_type": 1, "results": results}


def refresh(p):
    p["msg"]["poll"] = view(p)


def public(p):
    return {**p["msg"], "poll": view(p, True)}


def poll(cid, author, question, answers, shows=0, multi=False, anon=False, hours=48, votes=(), base=0, ago=0.0):
    """A poll message. Answers are texts or (text, emoji), votes lists of users."""
    x = M.message(cid, author, "", ago)
    media = [{"text": a} if isinstance(a, str) else {"text": a[0], "emoji": a[1]} for a in answers]
    ids = range(base + 1, base + 1 + len(media))
    p = {"msg": x, "q": question, "answers": dict(zip(ids, media)), "votes": {a: [] for a in ids},
         "shows": shows, "multi": multi, "anon": anon, "ends": time.time() + hours * 3600, "final": hours < 0}
    for a, who in zip(ids, votes):
        p["votes"][a] = [u["id"] for u in who]
    POLLS[x["id"]] = p
    refresh(p)
    return p


def result(p):
    """The message Fluxer posts when a poll closes."""
    counts = {a: len(v) for a, v in p["votes"].items()}
    best = max(counts.values())
    fields = [("poll_question_text", p["q"]), ("victor_answer_votes", str(best)), ("total_votes", str(sum(counts.values())))]
    winners = [a for a, n in counts.items() if n == best]
    if best and len(winners) == 1:
        media = p["answers"][winners[0]]
        fields += [("victor_answer_id", str(winners[0])), ("victor_answer_text", media["text"])]
        if e := media.get("emoji"):
            fields += [("victor_answer_emoji_name", e["name"])]
            if e.get("id"):
                fields += [("victor_answer_emoji_id", e["id"]), ("victor_answer_emoji_animated", "false")]
    x = p["msg"]
    return M.message(x["channel_id"], x["author"], "", type=46, mentions=[x["author"]],
                     message_reference={"channel_id": x["channel_id"], "message_id": x["id"]},
                     embeds=[{"type": "poll_result", "fields": [{"name": n, "value": v, "inline": False} for n, v in fields]}])


def setup(server):
    global M
    M = server
    g = M.GUILDS[-1]
    everyone = next(r for r in g["roles"] if r["id"] == g["id"])
    everyone["permissions"] = str(int(everyone["permissions"]) | SEND_POLLS)
    c = next(c for c in g["channels"] if c["name"] == "antennas")
    _, mira, theo, juniper, okonkwo, sasha, beatriz, kaito = M.USERS
    face = g["emojis"][1]
    made = [
        poll(c["id"], theo, "Which mast do we fix first?", ["East", "West"], votes=[[mira, sasha, kaito] + M.CROWD[:27], [juniper]], hours=-1, base=40, ago=900),
        poll(c["id"], mira, "Which evening suits the relay check?",
             [("Tuesday", {"id": None, "name": "\U0001F319"}), ("Thursday", {"id": face["id"], "name": face["name"], "animated": face["animated"]}), "The weekend"],
             votes=[[theo, juniper], [sasha]], base=10, ago=800),
        poll(c["id"], theo, "What should we bring?", ["Cable", "Fuses", "Soup"], shows=1, multi=True, hours=3, votes=[[mira], [mira, juniper], []], base=20, ago=700),
        poll(c["id"], juniper, "Who keeps the spare key?", ["Sasha", "Kaito"], shows=2, anon=True, votes=[[mira], [theo, okonkwo]], base=30, ago=600),
        poll(c["id"], M.ME, "Where do we meet?", ["At the station", "On the ridge"], votes=[[beatriz], []], base=50, ago=500),
        poll(c["id"], sasha, "Keep the night shift?", ["Yes", "No"], anon=True, votes=[[theo], [kaito]], base=60, ago=400),
        poll(c["id"], mira, "Who takes the last seat?", ["Me", "Not me"], votes=[[juniper], []], base=70, ago=300),
    ]
    first, evening = made[0], made[1]
    made[3]["mods"] = True
    refresh(made[3])
    first["msg"]["pinned"] = True
    note = result(first)
    reply = M.message(c["id"], juniper, "Thursday for me.", 100, type=19, referenced_message=evening["msg"])
    msgs = [x["msg"] for x in made]
    M.MSGS[c["id"]] = msgs[:1] + [note] + msgs[1:] + [reply]
    for x in M.MSGS[c["id"]]:
        x["guild_id"] = g["id"]
    c["last_message_id"] = reply["id"]
    M.READ[c["id"]] = {"id": c["id"], "last_message_id": reply["id"], "mention_count": 0}


def told(p, event, **d):
    x = p["msg"]
    M.emit(event, {"channel_id": x["channel_id"], "message_id": x["id"], "guild_id": x["guild_id"], **d})


def vote(p, user, ids):
    """Replaces what someone voted for and tells everyone the way Fluxer does."""
    changes = []
    for a, v in p["votes"].items():
        if (user in v) != (a in ids):
            v.append(user) if a in ids else v.remove(user)
            changes.append((a, a in ids))
    refresh(p)
    for a, added in changes:
        # Hidden results only say that the total moved, anonymous ones not who.
        d = {} if p["shows"] else {"answer_id": a} if p["anon"] else {"answer_id": a, "user_id": user}
        told(p, "MESSAGE_POLL_VOTE_" + ("ADD" if added else "REMOVE"), **d)
    if user == ME and (p["anon"] or p["shows"]):
        told(p, "MESSAGE_POLL_OWN_VOTES_UPDATE", answer_ids=sorted(ids))


def others(cid):
    """Two more people vote for the first answer of every open poll here."""
    for p in list(POLLS.values()):
        if p["msg"]["channel_id"] != cid or p["final"] or p["ends"] <= time.time():
            continue
        a = next(iter(p["answers"]))
        who = [u["id"] for u in M.STRANGERS if u["id"] not in p["votes"][a]]
        if not who:
            continue
        p["votes"][a] += who
        refresh(p)
        d = [{} if p["shows"] else {"answer_id": a} if p["anon"] else {"answer_id": a, "user_id": u} for u in who]
        told(p, "MESSAGE_POLL_VOTE_ADD_MANY", votes=d)


def refuse(code, message, status=400):
    return {"code": code, "message": message}, status


def rest(handler, method, path, q, b):
    if method == "GET" and "/messages" in path:
        # Who sees what depends on the time of asking.
        for p in POLLS.values():
            refresh(p)
    if method == "POST" and (m := re.fullmatch(r"/channels/(\d+)/messages", path)):
        if "poll" in b:
            return post(handler, m[1], b)
        if b.get("content") == "!votes":
            threading.Timer(.3, locked, (others, m[1])).start()
        if b.get("content") == "!soon":
            threading.Timer(.3, locked, (soon, handler, m[1])).start()
    m = re.fullmatch(r"/channels/(\d+)/polls/(\d+)/(expire|answers/@me|answers/(\d+))", path)
    if not m:
        return None
    p = POLLS.get(m[2])
    if not p or p["msg"]["channel_id"] != m[1]:
        return refuse("UNKNOWN_MESSAGE", "Unknown message", 404)
    ended = p["final"] or p["ends"] <= time.time()
    if m[3] == "expire":
        if p["msg"]["author"] is not M.ME:
            return refuse("CANNOT_END_OTHER_USERS_POLL", "You can only end your own polls", 403)
        p["ends"], p["final"] = time.time(), True
        refresh(p)
        M.emit("MESSAGE_UPDATE", public(p))
        handler.post(result(p))
        return p["msg"], 200
    if m[3] == "answers/@me":
        if q.get("session_id") != "s1":
            M.LOG.append("NO SESSION ID " + path)
        ids = b["answer_ids"]
        if ended:
            return refuse("POLL_EXPIRED", "This poll has expired")
        if len(ids) > 1 and not p["multi"]:
            return refuse("CANNOT_SELECT_MULTIPLE_ANSWERS", "Only one answer")
        if not all(a in p["answers"] for a in ids):
            return refuse("UNKNOWN_POLL_ANSWER", "Unknown answer", 404)
        if "last seat" in p["q"] and 71 in ids:
            return refuse("MAX_POLL_VOTES", "Too many votes")
        vote(p, ME, ids)
        return b"", 204
    a = int(m[4])
    visible = ended or p["shows"] == 0 or (p["shows"] == 1 and any(ME in v for v in p["votes"].values()))
    if p["anon"] or not visible:
        M.LOG.append("VOTERS OF A HIDDEN POLL " + path)
        return refuse("ACCESS_DENIED", "Not shown", 403)
    ids = sorted((u for u in p["votes"].get(a, []) if int(u) > int(q.get("after", 0))), key=int)
    everyone = M.USERS + M.STRANGERS + M.CROWD
    users = [next(x for x in everyone if x["id"] == u) for u in ids[:int(q.get("limit", 25))]]
    return {"users": users}, 200


def locked(f, *a):
    with M.lock:
        f(*a)


def soon(handler, cid):
    p = poll(cid, M.USERS[1], "Closing in a moment?", ["Yes", "No"], shows=2, hours=4 / 3600, votes=[[M.USERS[2]], []], base=80)
    handler.post(p["msg"])


def post(handler, cid, b):
    body = b["poll"]
    question, answers, hours = body["question"]["text"], body["answers"], body["duration"]
    texts = [a["poll_media"]["text"] for a in answers]
    if not (0 < len(question) <= 300 and 0 < len(texts) <= 10 and all(0 < len(t) <= 55 for t in texts) and 1 <= hours <= 768):
        return {"message": "Input Validation Error"}, 400
    shows = body.get("results_visibility", 2 if body["anonymous_voting"] else 0)
    media = [(a["poll_media"]["text"], a["poll_media"]["emoji"]) if "emoji" in a["poll_media"] else a["poll_media"]["text"] for a in answers]
    p = poll(cid, M.ME, question, media, shows=shows, multi=body["allow_multiselect"], anon=body["anonymous_voting"], hours=hours, base=90)
    p["msg"]["nonce"] = b.get("nonce")
    handler.post(p["msg"])
    return p["msg"], 200
