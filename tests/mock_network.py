"""Faults for the network tour. The normal server never sees them."""
import struct
import time


def handler(server):
    seen = set()
    replay = []
    attempts = {}

    def first(key):
        if key in seen:
            return False
        seen.add(key)
        return True

    def record(name, value=True):
        server.LOG.append(["FAULT", name, value])

    class Faulty(server.H):
        def do_POST(self):
            if self.headers.get("Content-Type", "").startswith("multipart/") and first("upload"):
                self.rfile.read(int(self.headers["Content-Length"]) // 2)
                record("half upload")
                return self.close()
            super().do_POST()

        def api(self, method, b):
            if self.path == "/.well-known/fluxer" and first("discovery"):
                record("offline start")
                return self.close()
            if method == "GET" and "/messages?" in self.path and first("history"):
                return self.out([{"unknown": True}])
            text = b.get("content") if isinstance(b, dict) else None
            if text == "!late":
                time.sleep(1.5)
            if text == "!expired":
                return self.out({"code": "UNAUTHORIZED"}, 401)
            if text == "!wrong":
                return self.out(b"{}")
            if text == "!cut":
                self.wfile.write(b'HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\n{"id":')
                return self.close()
            if text in ("!header", "!body"):
                if first(text):
                    attempts[text] = (time.monotonic(), b["nonce"])
                    if text == "!body":
                        return self.out({"retry_after": .4}, 429)
                    self.send_response(429)
                    self.send_header("Retry-After", "0.4")
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                began, nonce = attempts[text]
                if time.monotonic() - began < .38 or nonce != b["nonce"]:
                    server.LOG.append("early retry or changed nonce")
                record(text)
            if text in ("!outage", "!revoked"):
                with server.lock:
                    for s in list(server.SOCKS.values()):
                        if text == "!revoked":
                            with s.wl:
                                s.wfile.write(b"\x88\x02" + struct.pack(">H", 4004))
                        s.close()
                        server.SOCKS.pop(id(s), None)
            super().api(method, b)

        def post(self, m):
            if m["content"] == "!outage":
                replay.append(m)
            super().post(m)

        def op(self, f):
            if f["op"] == 2:
                super().op(f)
                self.frame({"op": 1, "d": None})
                return
            if f["op"] == 1 and f["d"] is not None:
                record("heartbeat")
            if f["op"] == 6 and replay:
                # The connection stays down long enough to see the HTTP reply.
                time.sleep(1)
                with server.lock:
                    self.seq = f["d"]["seq"] + 1  # a live-only event
                    server.SOCKS[id(self)] = self
                    saved = replay.pop()
                    self.event("MESSAGE_CREATE", saved)
                    other = server.message(saved["channel_id"], server.USERS[1], "replayed", 0)
                    self.post(other)
                    event = {"message_id": other["id"], "channel_id": other["channel_id"],
                             "user_id": server.USERS[2]["id"], "emoji": {"name": "x"}}
                    self.event("MESSAGE_REACTION_ADD", event)
                    self.frame({"op": 0, "t": "MESSAGE_REACTION_ADD", "s": self.seq, "d": event})
                    self.frame({"op": 0, "t": "RESUMED", "s": self.seq, "d": {}})
                    record("resumed")
                return
            super().op(f)

    return Faulty


def check(log, output):
    bad = []
    for fault in ("offline start", "half upload", "!header", "!body", "heartbeat", "resumed"):
        if ["FAULT", fault, True] not in log:
            bad.append("missing fault " + fault)
    for check in [
        'offline: true, pending 0, last "!outage"',
        'resumed: false, pending 0, last "replayed", reactions 1',
        'waiting: false, pending 1',
        'delivered: false, pending 0, last "!late"',
        'sent: false, pending 0, last "!body"',
        'uploaded: false, pending 0, last "retry upload"',
        'log session revoked: gone',
        'log session expired: gone',
        'log strangers resumed: 0',
    ]:
        if check not in output:
            bad.append("missing " + check)
    if sum(1 for x in log if isinstance(x, list) and x[:2] == ["WS", 2]) != 3:
        bad.append("expected three identifies including refused resume and signing back in")
    return bad
