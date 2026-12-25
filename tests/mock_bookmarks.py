"""Saved message copies, separate from the media picker."""
import re
import sys

S = sys.modules["__main__"]
items = []


def rest(method, path, q, b):
    if m := re.fullmatch(r"/channels/(\d+)/messages/pins", path):
        msgs = S.MSGS.get(m[1], [])
        if msgs and msgs[-1]["content"] == "!pins":
            S.LOG.append([method, path, q])
            more = not q.get("before")
            at = "2026-01-02T00:00:00.000Z" if more else "2026-01-01T00:00:00.000Z"
            return {"items": [{"message": msgs[-2 if more else -3], "pinned_at": at}], "has_more": more}, 200
    if path == "/users/@me/saved-messages" and method == "POST":
        msg = next(m for m in S.MSGS[b["channel_id"]] if m["id"] == b["message_id"])
        msg["saved"] = True
        item = dict(id=S.snow(), kind="message", name=None, source={**b, "type": "message"}, available=True, message=msg.copy())
        items.insert(0, item)
        S.emit("FAVORITE_ITEM_CREATE", {"item": item})
        return b"", 204
    if path == "/users/@me/favorites" and q.get("kind") == "message":
        S.LOG.append([method, path, q])
        if q.get("cursor") == "next+page":
            return {"items": [], "next_cursor": None}, 200
        return {"items": items, "next_cursor": "next+page" if items else None}, 200
    if method == "DELETE" and (m := re.fullmatch(r"/users/@me/(favorites|saved-messages)/(\d+)", path)):
        for item in items:
            src = item["source"]
            if (item["id"] if m[1] == "favorites" else src["message_id"]) == m[2]:
                items.remove(item)
                for msg in S.MSGS[src["channel_id"]]:
                    if msg["id"] == src["message_id"]:
                        msg["saved"] = False
                S.emit("FAVORITE_ITEM_DELETE", dict(kind="message", item_ids=[item["id"]], message_ids=[src["message_id"]], resync=False))
                return b"", 204
