"""Calls between nyxr and LiveKit's own client, over a real LiveKit server.

    python3 -m venv v && v/bin/pip install livekit numpy
    v/bin/python tests/voice.py PATH_TO_LIVEKIT_SERVER

Each side plays a tone of its own, and has to hear the other's. This needs no
microphone and makes no sound. It is not part of CI, because of what it downloads."""
import asyncio, base64, functools, hashlib, hmac, json, math, os, shutil, socket, subprocess, sys, tempfile, time, urllib.request
import numpy as np
from livekit import rtc

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
KEY, SECRET = "devkey", "a-secret-only-for-this-test-0123456789"


def token(who, room, speak=True, **more):
    b = lambda x: base64.urlsafe_b64encode(x).rstrip(b"=")
    now = int(time.time())
    grant = {"room": room, "roomJoin": True, "canPublish": speak, "canSubscribe": True, **more}
    body = {"iss": KEY, "sub": who, "nbf": now - 9, "exp": now + 600, "video": grant}
    head = b(b'{"alg":"HS256","typ":"JWT"}') + b"." + b(json.dumps(body).encode())
    return (head + b"." + b(hmac.new(SECRET.encode(), head, hashlib.sha256).digest())).decode()


def share(x, pitch):
    """How much of a sound is one tone, from 0 to 1."""
    if len(x) < 4800 or not np.any(x):
        return 0.0
    n = len(x)
    x = x * np.hanning(n)
    f = np.abs(np.fft.rfft(x)) ** 2
    at = round(pitch * n / 48000)
    return float(f[max(at - 4, 0):at + 5].sum() / f.sum())


class Peer:
    """LiveKit's own client, with a tone for a voice, or noise without a pitch."""

    def __init__(self, url, room, who, secret, pitch):
        self.url, self.room, self.who, self.secret, self.pitch = url, room, who, secret, pitch
        self.heard, self.speaking, self.muted = [], set(), []

    async def start(self):
        self.lk = rtc.Room()

        @self.lk.on("track_subscribed")
        def _(track, pub, who):
            asyncio.ensure_future(self.listen(track))

        @self.lk.on("active_speakers_changed")
        def _(who):
            self.speaking |= {p.identity for p in who}

        @self.lk.on("track_muted")
        def _(who, pub):
            self.muted.append((who.identity, True))

        @self.lk.on("track_unmuted")
        def _(who, pub):
            self.muted.append((who.identity, False))

        e2ee = None
        if self.secret:
            opt = rtc.KeyProviderOptions(shared_key=self.secret.encode(), ratchet_window_size=0)
            e2ee = rtc.E2EEOptions(key_provider_options=opt)
        await self.lk.connect(self.url, token(self.who, self.room), rtc.RoomOptions(auto_subscribe=True, encryption=e2ee))
        self.src = rtc.AudioSource(48000, 1)
        t = rtc.LocalAudioTrack.create_audio_track("microphone", self.src)
        opt = rtc.TrackPublishOptions(source=rtc.TrackSource.SOURCE_MICROPHONE)
        await self.lk.local_participant.publish_track(t, opt)
        self.job = asyncio.ensure_future(self.talk())

    async def talk(self):
        i = 0
        while True:
            t = np.arange(i, i + 480) / 48000
            i += 480
            wave = np.sin(2 * math.pi * self.pitch * t) if self.pitch else np.random.uniform(-1, 1, 480)
            s = (wave * 9000).astype(np.int16)
            await self.src.capture_frame(rtc.AudioFrame(s.tobytes(), 48000, 1, 480))

    async def listen(self, track):
        # A track that was replaced goes on in silence.
        self.track = track
        async for e in rtc.AudioStream(track, sample_rate=48000, num_channels=1):
            if self.track is not track:
                break
            self.heard.append((time.time(), np.frombuffer(e.frame.data, np.int16) / 32768))

    def since(self, t):
        return np.concatenate([x for at, x in self.heard if at >= t] or [np.zeros(0)])

    async def stop(self):
        self.job.cancel()
        await self.lk.disconnect()


class Nyxr:
    def __init__(self, exe, url, room, who, secret, pitch, seconds=60, speak=True, hold=False, **env):
        self.name = room
        self.file = tempfile.mktemp(suffix=".f32")
        call = f"{url} {token(who, room, speak)} {secret or '-'} {pitch} {seconds} {self.file} orders{' hold' * hold}"
        self.p = subprocess.Popen(
            [exe, "--ignored", "--nocapture", "--exact", "voice::tests::call_someone"],
            env={**os.environ, "NYXR_CALL": call, **env}, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

    def say(self, line):
        self.p.stdin.write(line + "\n")
        self.p.stdin.flush()

    def mark(self):
        return os.path.getsize(self.file)

    def since(self, at):
        with open(self.file, "rb") as f:
            f.seek(at - at % 8)
            b = f.read()
        return np.frombuffer(b[:len(b) // 8 * 8], np.float32)[::2]

    def stop(self):
        self.p.stdin.close()
        out = self.p.stdout.read()
        if "-k" in sys.argv:
            os.replace(self.file, f"/tmp/claude-1000/{self.name}.f32")
        self.p.wait(10)
        os.path.exists(self.file) and os.remove(self.file)
        return out


BAD = []


def check(what, ok, more=""):
    print("ok  " if ok else "FAIL", what, more)
    if not ok:
        BAD.append(what)


async def pair(exe, url, room, secret, peer_secret, **more):
    peer = Peer(url, room, "user_77_a", peer_secret, 700)
    await peer.start()
    n = Nyxr(exe, url, room, "user_55_b", secret, 440, **more)
    await asyncio.sleep(5)
    return peer, n


async def talk(exe, url, secret):
    name = "encrypted" if secret else "plain"
    peer, n = await pair(exe, url, name, secret, secret)
    a, b = share(peer.since(time.time() - 2), 440), share(n.since(n.mark() - 2 * 384000), 700)
    check(f"{name}: the other side hears nyxr", a > 0.95, f"{a:.3f}")
    check(f"{name}: nyxr hears the other side", b > 0.95, f"{b:.3f}")
    check(f"{name}: nyxr is shown as talking", "user_55_b" in peer.speaking)
    n.say("mute")
    await asyncio.sleep(1)
    t = time.time()
    await asyncio.sleep(1)
    quiet = np.abs(peer.since(t)).max(initial=0)
    check(f"{name}: muted is silent", quiet < 0.001, f"{quiet:.4f}")
    n.say("open")
    await asyncio.sleep(1.5)
    a = share(peer.since(time.time() - 0.8), 440)
    check(f"{name}: and back", a > 0.95, f"{a:.3f}")
    check(f"{name}: others see it", peer.muted[-2:] == [("user_55_b", True), ("user_55_b", False)], str(peer.muted))
    n.say("deaf")
    await asyncio.sleep(0.7)
    at = n.mark()
    await asyncio.sleep(0.7)
    check(f"{name}: deafened hears nothing", not np.any(n.since(at)))
    out = n.stop()
    await asyncio.sleep(0.7)
    check(f"{name}: gone when it hangs up", not peer.lk.remote_participants)
    check(f"{name}: nothing went wrong", "Live" in out and "Trouble" not in out and "Again" not in out)
    if "-v" in sys.argv or BAD:
        print(out)
    check(f"{name}: says who talks", "Talking([77]" in out)
    await peer.stop()


async def stranger(exe, url):
    peer, n = await pair(exe, url, "stranger", "ours", "theirs")
    got = n.since(n.mark() - 384000)
    check("without the secret there is only silence", not np.any(got), f"{share(got, 700):.3f}")
    got = np.abs(peer.since(time.time() - 1)).max(initial=0)
    check("and for the other side too", got < 0.001, f"{got:.4f}")
    out = n.stop()
    if BAD:
        print(out)
    await peer.stop()


async def around(exe, url, name, wait, **env):
    """A network that lets less through."""
    peer, n = await pair(exe, url, name, "s", "s", **env)
    await asyncio.sleep(wait)
    a, b = share(peer.since(time.time() - 1.5), 440), share(n.since(n.mark() - 576000), 700)
    check(f"{name}: sound goes both ways", a > 0.95 and b > 0.95, f"{a:.3f} {b:.3f}")
    # Long enough for a second round of whatever has to be renewed soon.
    await asyncio.sleep(4)
    a = share(peer.since(time.time() - 3), 440)
    check(f"{name}: and keeps going", a > 0.95, f"{a:.3f}")
    out = n.stop()
    check(f"{name}: on the first try", "Live" in out and "Again" not in out)
    if BAD:
        print(name, out)
    await peer.stop()


def permit(url, room, who, speak):
    b = {"room": room, "identity": who, "permission": {"can_publish": speak, "can_subscribe": True, "can_publish_data": True}}
    head = {"Authorization": "Bearer " + token("admin", room, roomAdmin=True), "Content-Type": "application/json"}
    to = url.replace("ws:", "http:") + "/twirp/livekit.RoomService/UpdateParticipant"
    urllib.request.urlopen(urllib.request.Request(to, json.dumps(b).encode(), head)).read()


async def stage(exe, url):
    """Someone who may only listen, until they are let speak."""
    peer, n = await pair(exe, url, "stage", None, None, speak=False)
    b = share(n.since(n.mark() - 384000), 700)
    check("stage: a listener hears", b > 0.95, f"{b:.3f}")
    check("stage: and isn't heard", not peer.heard)
    for turn in ("first", "second"):
        permit(url, "stage", "user_55_b", True)
        await asyncio.sleep(2.5)
        a = share(peer.since(time.time() - 1), 440)
        check(f"stage: a speaker is heard the {turn} time", a > 0.95, f"{a:.3f}")
        permit(url, "stage", "user_55_b", False)
        await asyncio.sleep(1)
        t = time.time()
        await asyncio.sleep(1)
        quiet = np.abs(peer.since(t)).max(initial=0)
        check(f"stage: and silent back in the audience", quiet < 0.001, f"{quiet:.4f}")
    b = share(n.since(n.mark() - 384000), 700)
    check("stage: hears all the time", b > 0.95, f"{b:.3f}")
    out = n.stop()
    check("stage: in one connection", "Again" not in out and "Failed" not in out)
    if BAD:
        print(out)
    await peer.stop()


async def key(exe, url):
    """Push to talk, and the sounds of the program itself."""
    peer, n = await pair(exe, url, "key", None, None, hold=True)
    quiet = np.abs(peer.since(time.time() - 2)).max(initial=0)
    check("key: silent until it is held", quiet < 0.001, f"{quiet:.4f}")
    n.say("hold")
    await asyncio.sleep(1.5)
    a = share(peer.since(time.time() - 0.8), 440)
    check("key: heard while it is held", a > 0.95, f"{a:.3f}")
    n.say("let go")
    await asyncio.sleep(1)
    quiet = np.abs(peer.since(time.time() - 0.4)).max(initial=0)
    check("key: silent again", quiet < 0.001, f"{quiet:.4f}")
    check("key: nobody is told about a mute", not peer.muted)
    n.say("deaf")
    await asyncio.sleep(0.7)
    at, t = n.mark(), time.time()
    n.say("sound")
    await asyncio.sleep(1)
    own, theirs = np.abs(n.since(at)).max(initial=0), np.abs(peer.since(t)).max(initial=0)
    check("key: the program's sounds are heard while deafened", own > 0.05, f"{own:.3f}")
    check("key: but not by others", theirs < 0.001, f"{theirs:.4f}")
    out = n.stop()
    if BAD:
        print(out)
    await peer.stop()


async def restart(exe, port, server):
    """The server goes away in the middle and comes back."""
    url = f"ws://127.0.0.1:{port}"
    n = Nyxr(exe, url, "again", "user_55_b", "s", 440)
    await asyncio.sleep(3)
    server.kill()
    server.wait()
    await asyncio.sleep(1)
    serve(sys.argv[1], port)
    await asyncio.sleep(1)
    peer = Peer(url, "again", "user_77_a", "s", 700)
    await peer.start()
    await asyncio.sleep(9)
    a, b = share(peer.since(time.time() - 1), 440), share(n.since(n.mark() - 384000), 700)
    check("the call comes back after the server did", a > 0.95 and b > 0.95, f"{a:.3f} {b:.3f}")
    out = n.stop()
    if BAD:
        print(out)
    check("and it said so", "Again" in out)
    await peer.stop()


async def whole(url, port=17899):
    """The client itself, from joining in the sidebar to sound. Its microphone hears
    the speakers too, and that must not come back to the other side."""
    d = tempfile.mkdtemp()
    os.mkdir(d + "/nyxr")
    open(d + "/nyxr/config.toml", "w").write(f'instance = "http://127.0.0.1:{port}"\nnoise_removal = false\necho_removal = {ECHO}\n')
    open(d + "/script", "w").write("size 1000 700\nwait 300\npress Login\nwait 4000\nkey ctrl+k\ntype off\nkey enter\nwait 900\npress Voice(\n" + "wait 1000\n" * 8
                                 + "press-right Profile(1001)\nwait 200\nslide Volume(1001 25\nrelease\n" + "wait 1000\n" * 5)
    mock = subprocess.Popen([os.environ.get("MOCK_PYTHON", "/usr/bin/python3"), ROOT + "/tests/mock_server.py", "--port", str(port), "--voice", url, KEY, SECRET], stdout=subprocess.PIPE)
    SERVERS.append(mock)
    mock.stdout.readline()
    env = {**os.environ, "XDG_CONFIG_HOME": d, "XDG_CACHE_HOME": d, "NYXR_TONE": f"440 {d}/heard echo"}
    app = subprocess.Popen([ROOT + "/target/debug/nyxr", "--script", d + "/script"], env=env)
    room = None
    for _ in range(60):
        await asyncio.sleep(0.25)
        log = json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/log"))
        if room := next((x[2]["channel_id"] for x in log if x[:2] == ["WS", 4]), None):
            break
    if not room:
        return check("the whole client: joins", False, str(log[-3:]))
    peer = Peer(url, room, "user_1001_peer", "the-room-key", None)
    await peer.start()
    await asyncio.sleep(5)
    a = share(peer.since(time.time() - 1.5), 440)
    loud = lambda: np.abs(np.frombuffer(open(d + "/heard", "rb").read()[-384000:], np.float32)).mean()
    b = loud()
    check("the whole client: heard without echo", a > 0.95, f"{a:.3f}")
    check("the whole client: hears the other side", b > 0.05, f"{b:.3f}")
    # By now the script has turned them down to about 45 %.
    await asyncio.sleep(5)
    less = loud() / b
    check("the whole client: a volume can be turned down", 0.35 < less < 0.55, f"{less:.2f}")
    await asyncio.to_thread(app.wait, 20)
    await peer.stop()
    shutil.rmtree(d)


SERVERS = []
# To see that the test would notice an echo.
ECHO = "false" if "--with-echo" in sys.argv else "true"


def certificate():
    d = tempfile.mkdtemp()
    subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "2",
                    "-subj", "/CN=localhost.localdomain", "-addext", "subjectAltName=DNS:localhost.localdomain", "-addext", "basicConstraints=critical,CA:FALSE",
                    "-keyout", d + "/key", "-out", d + "/cert"], check=True, capture_output=True)
    return d


def address():
    """This computer's own in its network. Nothing is sent to find it out."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.connect(("192.0.2.1", 9))
        return s.getsockname()[0]


def serve(exe, port, relay=None):
    if socket.socket().connect_ex(("127.0.0.1", port)) == 0:
        sys.exit(f"something else is using port {port}")
    # A relay really goes to the address that the server names.
    ip = address() if relay else "127.0.0.1"
    conf = {"port": port, "bind_addresses": ["127.0.0.1"], "keys": {KEY: SECRET},
            "rtc": {"tcp_port": port + 1, "udp_port": port + 2, "node_ip": ip, "use_external_ip": False},
            "logging": {"level": "info"}}
    if relay:
        # On other networks of this computer, such as Docker's, it would answer from the wrong address.
        conf["rtc"]["ips"] = {"includes": [ip + "/32"]}
        conf["turn"] = {"enabled": True, "domain": "localhost.localdomain", "tls_port": port + 3, "cert_file": relay + "/cert", "key_file": relay + "/key",
                        "allow_restricted_peer_cidrs": [ip + "/32"]}
    log = open(os.path.join(tempfile.gettempdir(), f"livekit-{port}.log"), "w")
    p = subprocess.Popen([exe, "--config-body", json.dumps(conf), "--node-ip", ip], stdout=log, stderr=log)
    SERVERS.append(p)
    for _ in range(100):
        try:
            socket.create_connection(("127.0.0.1", port), 1).close()
            return p
        except OSError:
            time.sleep(0.05)
    sys.exit("the voice server did not start")


async def main():
    subprocess.run(["cargo", "build"], cwd=ROOT, check=True)
    build = subprocess.run(["cargo", "test", "--no-run", "--message-format=json"], cwd=ROOT, stdout=subprocess.PIPE, check=True)
    exe = [json.loads(l).get("executable") for l in build.stdout.splitlines()]
    exe = [e for e in exe if e][-1]
    ssl = certificate()
    _, other = serve(sys.argv[1], 17880), serve(sys.argv[1], 17890)
    serve(sys.argv[1], 17870, ssl)
    url = "ws://127.0.0.1:17880"
    case = functools.partial
    cases = [case(talk, exe, url, None), case(talk, exe, url, "a-secret-of-the-room"), case(stranger, exe, url), case(whole, url),
             case(around, exe, url, "without UDP", 1, NYXR_SHUT="udp"),
             case(around, exe, "ws://127.0.0.1:17870", "only TLS", 3, NYXR_SHUT="udp tcp", NYXR_ROOT=ssl + "/cert", NYXR_RELAY_PORT="17873"),
             case(stage, exe, url), case(key, exe, url), case(restart, exe, 17890, other)]
    # -o NAME runs one of them.
    one = sys.argv[sys.argv.index("-o") + 1] if "-o" in sys.argv else None
    try:
        # Not all at once: a computer that is too busy sounds bad.
        for some in (cases[:4], cases[4:]):
            await asyncio.gather(*[c() for c in some if one in (None, c.func.__name__)])
    finally:
        for p in SERVERS:
            p.kill()
        shutil.rmtree(ssl)
    sys.exit(1 if BAD else 0)


if __name__ == "__main__":
    asyncio.run(main())
