"""One account with made-up verification methods. Record outcomes only."""
import json

NAMES = ["nyxr", "Passkey", "Password", "Authenticator", "Backup", "Email", "Tablet"]
left = list(range(len(NAMES)))
sent = 0


def answer(h, path, body, log):
    global sent
    def mark(event):
        log.append(["device", event, {}])

    def fail():
        log.append("wrong sign-out request")
        h.out({}, 400)

    if h.headers.get("Authorization") != "mock-token":
        return fail()
    jwt = h.headers.get("X-Fluxer-Sudo-Mode-JWT")
    if path == "/auth/sessions":
        if jwt or h.command != "GET":
            return fail()
        if left == [0]:
            mark("only-current")
        return h.out([{"id_hash": f"test{i}", "current": i == 0, "client_info": {"browser": NAMES[i]}} for i in left])
    if h.command != "POST":
        return fail()
    if path == "/users/@me/sudo/email-code":
        if body or jwt:
            return fail()
        sent += 1
        mark("email-sent")
        return h.out({"ticket": f"fake-ticket-{sent}", "code_expires_at": "2099-01-01T10:00:00Z",
                      "resend_available_at": "2020-01-01T10:00:00Z"})
    ids = body.pop("session_id_hashes", [])
    if not ids or "test0" in ids or any(i not in [f"test{k}" for k in left] for i in ids):
        return fail()

    def challenge(*methods):
        mark("challenge-" + methods[0])
        return h.out({"code": "SUDO_MODE_REQUIRED", "has_mfa": "password" not in methods,
                      "methods": {k: True for k in methods}}, 403)

    def done(method, token=None):
        mark(method)
        left[:] = [i for i in left if f"test{i}" not in ids]
        h.send_response(204)
        if token:
            h.send_header("X-Fluxer-Sudo-Mode-JWT", token)
        h.end_headers()

    if ids == ["test1"] and not body and not jwt:
        return challenge("webauthn")
    if ids == ["test2"] and not jwt:
        if not body:
            return challenge("password")
        if body == {"password": "mock-wrong-try"}:
            mark("incorrect")
            return h.out({"code": "INVALID_FORM_BODY", "errors": [{"path": "password", "message": "mock-wrong-try"}]}, 400)
        if body == {"password": "mock-slow-down"}:
            mark("limited")
            return h.out({"code": "RATE_LIMITED"}, 429)
        if body == {"password": "mock-lost-link"}:
            mark("offline")
            h.close_connection = True
            return
        if body == {"password": "mock-accepted"}:
            return done("password")
    if ids == ["test3"] and not jwt:
        if not body:
            return challenge("totp", "backup_codes")
        if body == {"mfa_method": "totp", "mfa_code": "153682"}:
            return done("totp", "fake-grant-a")
    if ids == ["test4"]:
        if jwt == "fake-grant-a" and not body:
            mark("expired-grant")
            return challenge("totp", "backup_codes")
        if not jwt and body == {"mfa_method": "totp", "mfa_code": "fake-backup"}:
            return done("backup", "fake-grant-b")
    if ids == ["test5"]:
        if jwt == "fake-grant-b" and not body:
            return challenge("email_code")
        if not jwt and body == {"mfa_method": "email_code", "email_code_ticket": f"fake-ticket-{sent}", "email_code": "457196"}:
            if sent == 1:
                mark("expired-ticket")
                return h.out({"code": "SIGN_IN_CODE_EXPIRED"}, 400)
            return done("email", "fake-grant-c")
    if ids == ["test1", "test6"] and not body and jwt == "fake-grant-c":
        return done("all-others", jwt)
    fail()


def check(log, output, conf):
    events = [entry[1] for entry in log if isinstance(entry, list) and entry[0] == "device"]
    expected = ["challenge-webauthn", "challenge-password", "challenge-password", "incorrect", "limited", "offline", "password",
                "challenge-totp", "totp", "expired-grant", "challenge-totp", "backup", "challenge-email_code",
                "email-sent", "expired-ticket", "email-sent", "email", "all-others", "only-current"]
    if events != expected:
        return [f"unexpected verification steps {events}"]
    data = output + json.dumps(log)
    for f in conf.iterdir():
        if f.is_file() and f.name != "session":
            data += f.read_text(errors="ignore")
    private = ["mock-wrong-try", "mock-slow-down", "mock-lost-link", "mock-accepted", "fake-backup",
               "fake-ticket-", "fake-grant-", "mock-cancelled", '"153682"', '"457196"']
    return ["verification data leaked"] if any(s in data for s in private) else []
