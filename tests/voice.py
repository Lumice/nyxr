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
        self.pictures, self.readers = [], {}
        self.desktop = []

    async def start(self):
        self.lk = rtc.Room()

        @self.lk.on("track_subscribed")
        def _(track, pub, who):
            if pub.source in (rtc.TrackSource.SOURCE_SCREENSHARE, rtc.TrackSource.SOURCE_CAMERA):
                self.readers[pub.sid] = asyncio.ensure_future(self.watch(track, pub))
            elif pub.source == rtc.TrackSource.SOURCE_SCREENSHARE_AUDIO:
                self.readers[pub.sid] = asyncio.ensure_future(self.listen_screen(track))
            elif track.kind == rtc.TrackKind.KIND_AUDIO:
                asyncio.ensure_future(self.listen(track))

        @self.lk.on("track_unsubscribed")
        def _(track, pub, who):
            # LiveKit may reuse the receiver. An old reader would then report
            # the next screen's pictures under the previous publication.
            if reader := self.readers.pop(pub.sid, None):
                reader.cancel()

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
        # Like Fluxer, this locks sound and pictures, but not the messages between clients.
        await self.lk.connect(self.url, token(self.who, self.room), rtc.RoomOptions(auto_subscribe=True, e2ee=e2ee))
        self.src = rtc.AudioSource(48000, 1)
        t = rtc.LocalAudioTrack.create_audio_track("microphone", self.src)
        opt = rtc.TrackPublishOptions(source=rtc.TrackSource.SOURCE_MICROPHONE)
        await self.lk.local_participant.publish_track(t, opt)
        self.job = asyncio.ensure_future(self.talk())

    async def watch(self, track, pub):
        stream = rtc.VideoStream(track, capacity=1, format=rtc.VideoBufferType.I420)
        try:
            async for event in stream:
                f = event.frame
                # LiveKit sends an 8x8 picture when the track ends.
                if f.height <= 16:
                    continue
                colour = [f.get_plane(i)[0] for i in range(3)]
                row = np.frombuffer(f.get_plane(0), np.uint8).reshape(f.height, f.width)[min(350, f.height - 1)]
                self.pictures.append((pub.sid, pub.name, f.width, f.height, colour, int(row.argmax())))
        finally:
            await stream.aclose()

    async def talk(self):
        i = 0
        while True:
            t = np.arange(i, i + 480) / 48000
            i += 480
            wave = np.sin(2 * math.pi * self.pitch * t) if self.pitch else np.random.uniform(-1, 1, 480)
            s = (wave * 9000).astype(np.int16)
            await self.src.capture_frame(rtc.AudioFrame(s.tobytes(), 48000, 1, 480))

    async def listen_screen(self, track):
        stream = rtc.AudioStream(track, sample_rate=48000, num_channels=2)
        try:
            async for e in stream:
                self.desktop.append(np.frombuffer(e.frame.data, np.int16).reshape(-1, 2).copy())
        finally:
            await stream.aclose()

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


class Sharer(Peer):
    """The same, sharing a screen of one colour that changes, with a pitch of its own."""

    async def share(self, codec, w=1280, h=720):
        self.hellos, self.colour = [], (200, 40, 40)

        @self.lk.on("data_received")
        def _(d):
            # A late data packet can outlive its sender.
            if d.participant is not None:
                self.hellos.append((d.participant.identity, d.topic, json.loads(d.data)))

        self.w, self.h = w, h
        self.film = rtc.VideoSource(self.w, self.h, is_screencast=True)
        t = rtc.LocalVideoTrack.create_video_track("screen", self.film)
        opt = rtc.TrackPublishOptions(source=rtc.TrackSource.SOURCE_SCREENSHARE, video_codec=codec, simulcast=False)
        if hasattr(rtc, "VideoEncoderBackend"):
            opt.video_encoder = rtc.VideoEncoderBackend.ENCODER_BACKEND_SOFTWARE
        self.screen = await self.lk.local_participant.publish_track(t, opt)
        self.sound = rtc.AudioSource(48000, 1)
        t = rtc.LocalAudioTrack.create_audio_track("screen_audio", self.sound)
        await self.lk.local_participant.publish_track(t, rtc.TrackPublishOptions(source=rtc.TrackSource.SOURCE_SCREENSHARE_AUDIO))
        self.jobs = [asyncio.ensure_future(self.show()), asyncio.ensure_future(self.play())]

    def send_picture(self, n, colour):
        f = np.empty((self.h, self.w, 4), np.uint8)
        f[:] = (*colour, 255)
        # Something that moves, and something hard to pack.
        f[300:340, n * 8 % 1200:][:, :40] = 255
        f[:64] = np.random.randint(0, 255, (64, self.w, 1), np.uint8)
        self.film.capture_frame(rtc.VideoFrame(self.w, self.h, rtc.VideoBufferType.RGBA, f.tobytes()))

    async def show(self):
        # Four HD producers share this event loop with eight 10 ms audio
        # sources. Never block the audio while making or submitting a picture.
        n = 0
        while True:
            await asyncio.to_thread(self.send_picture, n, self.colour)
            n += 1
            await asyncio.sleep(1 / 30)

    async def play(self):
        i = 0
        while True:
            t = np.arange(i, i + 480) / 48000
            i += 480
            await self.sound.capture_frame(rtc.AudioFrame((np.sin(2 * math.pi * 1100 * t) * 9000).astype(np.int16).tobytes(), 48000, 1, 480))

    async def stop(self):
        [j.cancel() for j in self.jobs]
        await super().stop()


class Nyxr:
    def __init__(self, exe, url, room, who, secret, pitch, seconds=60, speak=True, hold=False, **env):
        self.name = room
        self.file = tempfile.mktemp(suffix=".f32")
        call = f"{url} {token(who, room, speak)} {secret or '-'} {pitch} {seconds} {self.file} orders{' hold' * hold}"
        self.out = tempfile.mktemp(suffix=".txt")
        self.p = subprocess.Popen(
            [exe, "--ignored", "--nocapture", "--exact", "voice::tests::call_someone"],
            env={**os.environ, "NYXR_CALL": call, **env}, stdin=subprocess.PIPE, stdout=open(self.out, "w"), text=True)

    def look(self):
        """What is on show: state, width, height, the mean of the three planes, and whether it is paused."""
        n = open(self.out).read().count("look ")
        self.say("look")
        for _ in range(100):
            time.sleep(0.02)
            v = [l.split() for l in open(self.out).read().splitlines() if l.startswith("look ")]
            if len(v) > n:
                l = v[-1]
                return l[1], int(l[2]), int(l[3]), [int(x.strip("[],")) for x in l[4:7]], l[-1] == "true"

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
        self.p.wait(10)
        out = open(self.out).read()
        os.remove(self.out)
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


async def cameras(exe, url):
    """Use only the test binary's generated YUYV source and software VP8."""
    room, secret = "cameras", "camera-key"
    peer = Sharer(url, room, "user_77_a", secret, 700)
    await peer.start()
    n = Nyxr(exe, url, room, "user_55_b", secret, 440, seconds=100)
    await asyncio.sleep(3)
    baseline = Cost(n.p.pid)

    async def paint(seconds):
        until = time.time() + seconds
        while time.time() < until:
            n.say("draw")
            await asyncio.sleep(1 / 30)

    async def measure(name):
        await paint(2)
        a = Cost(n.p.pid)
        await paint(3)
        b = Cost(n.p.pid)
        print(f"     {name}: {b.mb:.1f} MiB private dirty ({b.mb-baseline.mb:+.1f}), {b.rss:.1f} MiB RSS, {b.since(a)}")
        count = open(n.out).read().count("sizes ")
        n.say("sizes")
        for _ in range(100):
            await asyncio.sleep(.05)
            lines = [l[6:] for l in open(n.out).read().splitlines() if l.startswith("sizes ")]
            if len(lines) > count:
                return json.loads(lines[-1])
        return []

    n.say("camera")
    preview = await measure("sending camera including preview")
    check("camera: preview available", preview == [[1280, 720, 100]], str(preview))
    photos = [p for p in peer.pictures if p[1] == ""]
    check("camera: encrypted moving 720p", len({p[-1] for p in photos}) > 10 and
          all(p[2:4] == (1280, 720) and abs(p[4][0] - 100) < 6 for p in photos), str(photos[-1:]))
    n.say("share")
    await asyncio.sleep(3)
    tracks = lambda: [t.source for p in peer.lk.remote_participants.values() for t in p.track_publications.values()]
    check("camera: the screen is silent by default", rtc.TrackSource.SOURCE_SCREENSHARE_AUDIO not in tracks())
    check("camera: sends both", rtc.TrackSource.SOURCE_CAMERA in tracks() and rtc.TrackSource.SOURCE_SCREENSHARE in tracks()
          and {p[1] for p in peer.pictures[-20:]} == {"", "screen"})
    n.say("own")
    await asyncio.sleep(1.5)
    own = [json.loads(l[4:]) for l in open(n.out).read().splitlines() if l.startswith("own ")]
    check("sharing: a small preview, only while the window draws", own and own[0][:2] == [480, 270]
          and abs(own[0][2][0] - 92) < 8 and own[0][3:] == [True, False], str(own))
    n.say("off")
    await asyncio.sleep(1)
    first = len(peer.pictures)
    await asyncio.sleep(1)
    check("camera: off leaves the screen alone", rtc.TrackSource.SOURCE_CAMERA not in tracks() and
          len(peer.pictures) > first and all(p[1] == "screen" for p in peer.pictures[first:]))
    n.say("stop")
    await asyncio.sleep(1)

    async def send(who, i):
        source = rtc.VideoSource(1280, 720)
        track = rtc.LocalVideoTrack.create_video_track("", source)
        opt = rtc.TrackPublishOptions(source=rtc.TrackSource.SOURCE_CAMERA, video_codec=VP8, simulcast=True)
        if hasattr(rtc, "VideoEncoderBackend"):
            opt.video_encoder = rtc.VideoEncoderBackend.ENCODER_BACKEND_SOFTWARE
        await who.lk.local_participant.publish_track(track, opt)
        data = np.full((1080, 1280), 128, np.uint8)
        x = 0
        while True:
            data[:720] = 50 + 40 * i
            data[320:410, x:x + 64] = 235
            x = (x + 16) % 1200
            source.capture_frame(rtc.VideoFrame(1280, 720, rtc.VideoBufferType.I420, data.tobytes()))
            await asyncio.sleep(1 / 30)

    others = [Peer(url, room, f"user_{78+i}_{conn}", secret, 500) for i, conn in enumerate("cde")]
    jobs = [asyncio.create_task(send(peer, 0))]
    n.say("tiles a")
    one = await measure("watching one camera")
    check("camera: watches an encrypted large layer", one and one[0][:2] == [1280, 720] and abs(one[0][2] - 50) < 6, str(one))
    for i, other in enumerate(others):
        await other.start()
        jobs.append(asyncio.create_task(send(other, i + 1)))
    n.say("tiles a c d e")
    four = await measure("watching four cameras")
    check("camera: four different small layers", len(four) == 4 and all(0 < h <= 180 and abs(y - 50 - 40*i) < 6
          for i, (_, h, y) in enumerate(four)), str(four))
    await peer.share(VP8)
    n.say("tiles a c screen")
    both = await measure("two cameras with a screen")
    check("camera: watches both sources from one person", len(both) == 3 and all(t[0] for t in both)
          and both[-1][:2] == [1280, 720] and abs(both[0][2] - 50) < 6, str(both))
    n.say("unwatch")
    await asyncio.sleep(1)
    check("camera: closed decoders exit", "screen" not in Cost(n.p.pid).cpu)
    n.say("camera")
    await asyncio.sleep(2)
    permit(url, room, "user_55_b", False)
    await asyncio.sleep(1)
    out = n.stop()
    check("camera: permission loss stops capture", out.count("Camera(2, true)") == 2 and out.count("Camera(2, false)") == 2
          and "Again" not in out and "Failed" not in out)
    if BAD or "-v" in sys.argv:
        print([l for l in out.splitlines() if "Picture" not in l][-30:])
    for job in jobs:
        job.cancel()
    await asyncio.gather(*jobs, return_exceptions=True)
    for other in [peer, *others]:
        await other.stop()


async def sending(exe, url, secret):
    name = "sending locked" if secret else "sending"
    peer, n = await pair(exe, url, name, secret, secret)
    before = Cost(n.p.pid)

    def tracks():
        return {t.source: t for p in peer.lk.remote_participants.values() for t in p.track_publications.values()}

    sound = rtc.TrackSource.SOURCE_SCREENSHARE_AUDIO
    video = rtc.TrackSource.SOURCE_SCREENSHARE
    mic = rtc.TrackSource.SOURCE_MICROPHONE
    original = tracks().get(mic)
    n.say("share sound")
    await asyncio.sleep(2)
    a = Cost(n.p.pid)
    first = len(peer.pictures)
    await asyncio.sleep(4)
    b = Cost(n.p.pid)
    pics = peer.pictures[first:]
    print(f"     {name}: {len(pics) / (b.at - a.at):.1f} fps, {b.mb:.1f} MiB private dirty ({b.mb-before.mb:+.1f}), "
          f"{b.files:.1f} MiB private clean, {b.rss:.1f} MiB RSS, {b.since(a)}")
    check(f"{name}: moving 1080p screen", len({p[-1] for p in pics}) > 10 and
          all(p[1:4] == ("screen", 1920, 1080) and near(p[4], (200, 40, 40)) for p in pics), str(pics[-1:]))
    sharing = tracks()
    check(f"{name}: separate screen sound", sound in sharing and sharing[sound].name == "", str(sharing))
    samples = np.concatenate(peer.desktop or [np.zeros((0, 2))])[-48000:]
    left, right = share(samples[:, 0], 900), share(samples[:, 1], 1300)
    check(f"{name}: stereo, no voice in the screen", min(left, right) > 0.9, f"{left:.3f}, {right:.3f}")
    check(f"{name}: microphone stays separate", share(peer.since(time.time() - 1), 440) > 0.95)
    n.say("lower quality")
    await asyncio.sleep(1.5)
    first, start = len(peer.pictures), time.monotonic()
    await asyncio.sleep(2)
    smaller = peer.pictures[first:]
    check(f"{name}: live switch to 720p at up to 15 fps",
          0 < len(smaller) <= (time.monotonic() - start) * 15 + 3 and
          all(p[2:4] == (1280, 720) for p in smaller) and
          all(t in tracks() and t in sharing and tracks()[t].sid == sharing[t].sid for t in (video, sound, mic)),
          f"{len(smaller)} pictures, last {smaller[-1:]}")
    n.say("normal quality")
    await asyncio.sleep(1.5)
    check(f"{name}: live switch back to 1080p", bool(peer.pictures) and peer.pictures[-1][2:4] == (1920, 1080))
    n.say("stop")
    await asyncio.sleep(2)
    after = Cost(n.p.pid)
    print(f"     {name} stopped: {after.mb:.1f} MiB private dirty, {after.rss:.1f} MiB RSS")
    check(f"{name}: capture thread ended", "sharing" not in after.cpu)
    check(f"{name}: only the original microphone remains", original and list(tracks()) == [mic]
          and tracks()[mic].sid == original.sid, str(tracks()))
    check(f"{name}: voice goes on", share(peer.since(time.time() - 1), 440) > 0.95)
    first = len(peer.pictures)
    n.say("share sound")
    await asyncio.sleep(3)
    again = peer.pictures[first:]
    check(f"{name}: can share again", bool(again and pics) and all(p[0] != pics[-1][0] and near(p[4], (200, 40, 40)) for p in again),
          f"{len(again)} pictures, last {again[-1:]}")
    check(f"{name}: audio restarts", sound in tracks())
    n.say("mute")
    await asyncio.sleep(.5)
    peer.desktop.clear()
    await asyncio.sleep(1)
    samples = np.concatenate(peer.desktop or [np.zeros((0, 2))])
    check(f"{name}: muting the microphone leaves screen sound on", share(samples[:, 0], 900) > 0.9)
    n.say("open")
    n.say("silence")
    await asyncio.sleep(1.5)
    check(f"{name}: can turn off only screen sound", set(tracks()) == {mic, video}
          and share(peer.since(time.time() - 1), 440) > 0.95, str(tracks()))
    permit(url, name, "user_55_b", False)
    await asyncio.sleep(1.5)
    out = n.stop()
    check(f"{name}: permission loss stops the share", out.count("Sharing(1, false)") == 2 and "Again" not in out)
    if BAD or "-v" in sys.argv:
        print(out)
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
    n.say("share")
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
    check("stage: no screen without permission", "Sharing(1, false)" in out and "Sharing(1, true)" not in out)
    check("stage: in one connection", "Again" not in out and "Failed" not in out)
    if BAD:
        print(out)
    await peer.stop()


def yuv(rgb):
    """What a browser makes of a colour."""
    r, g, b = rgb
    return [16 + (66 * r + 129 * g + 25 * b) / 256, 128 + (-38 * r - 74 * g + 112 * b) / 256, 128 + (112 * r - 94 * g - 18 * b) / 256]


def near(got, rgb):
    return all(abs(a - b) < 14 for a, b in zip(got, yuv(rgb)))


def understood(m):
    """What Fluxer's own client asks of this message before it takes it."""
    d = m["d"]
    names = {"opus", "AV1", "H265", "H264", "VP9", "VP8"}
    return (m["op"] == 1 and d["protocol"] == "livekit" and d["data"]["mode"] == "livekit-sfu" and 0 < len(d["codecs"]) <= 16
            and all(c["name"] in names and c["type"] == ("audio" if c["name"] == "opus" else "video") and 0 <= c["payload_type"] <= 255
                    and 0 <= c.get("rtx_payload_type", 0) <= 255 and 0 <= c["priority"] <= 65535 and {type(c.get(k, True)) for k in ("encode", "decode")} == {bool} for c in d["codecs"])
            and d["rtc_connection_id"] is None and d["experiments"] == [])


async def film(exe, url, name, codec, secret, **env):
    """Watching a shared screen."""
    peer = Sharer(url, name, "user_77_a", secret, 700)
    await peer.start()
    await peer.share(codec)
    n = Nyxr(exe, url, name, "user_55_b", secret, 440, **env)
    await asyncio.sleep(4)
    quiet = share(n.since(n.mark() - 384000), 1100)
    check(f"{name}: nothing of the screen before it is watched", quiet < 0.1, f"{quiet:.3f}")
    hello = [m for who, topic, m in peer.hellos if who == "user_55_b" and topic == "fluxer.rtc.codec-negotiation.v1"]
    can = {c["name"] for m in hello for c in m["d"]["codecs"] if c.get("decode")} if hello else set()
    check(f"{name}: says what it can show", bool(hello) and all(map(understood, hello)) and can == {"opus", "H264", "VP8"}, f"{len(hello)} {sorted(can)}")
    before = len(peer.hellos)
    for _ in range(2):
        await peer.lk.local_participant.publish_data(json.dumps(hello[0]) if hello else "{}", topic="fluxer.rtc.codec-negotiation.v1")
        await asyncio.sleep(0.7)
    check(f"{name}: answers a hello once", len(peer.hellos) == before + 1, f"{len(peer.hellos) - before}")
    n.say("watch a")
    await asyncio.sleep(3)
    got = await asyncio.to_thread(n.look)
    check(f"{name}: shows the screen", got[:3] == ("Playing", 1280, 720) and near(got[3], peer.colour), str(got))
    at = n.mark()
    for i in range(3):
        peer.colour = [(40, 180, 60), (30, 60, 200), (220, 220, 220)][i]
        await asyncio.sleep(1.6 if env else 0.9)
        got = await asyncio.to_thread(n.look)
        check(f"{name}: and what changes on it", got[0] == "Playing" and near(got[3], peer.colour), str(got))
    s = n.since(at)
    a, b = share(s, 1100), share(s, 700)
    check(f"{name}: with its sound, next to the voice", a > 0.25 and b > 0.25, f"{a:.3f} {b:.3f}")
    if not env:
        # A window nobody sees needs no pictures, and shows them again when it is seen.
        await asyncio.sleep(4.5)
        slept = await asyncio.to_thread(n.look)
        peer.colour = (200, 40, 40)
        await asyncio.sleep(1.5)
        got = await asyncio.to_thread(n.look)
        check(f"{name}: pauses unseen and goes on", slept[4] and not got[4] and near(got[3], peer.colour), f"{slept} {got}")
    n.say("unwatch")
    await asyncio.sleep(1)
    at = n.mark()
    await asyncio.sleep(1)
    a = share(n.since(at), 1100)
    check(f"{name}: silent when it is closed", a < 0.1, f"{a:.3f}")
    out = n.stop()
    check(f"{name}: nothing went wrong", "Trouble" not in out and "Again" not in out and "Failed" not in out)
    if BAD or "-v" in sys.argv:
        print(name, out[-6000:])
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
    await asyncio.sleep(2)
    n.say("share")
    n.say("camera")
    await asyncio.sleep(2)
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
    check("the camera stops and stays off", out.count("Camera(2, true)") == 1 and "Camera(2, false)" in out and not peer.pictures)
    check("the screen stops and stays off", out.count("Sharing(1, true)") == 1 and "Sharing(1, false)" in out)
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


class Cost:
    """What a program takes of the computer: megabytes of its own, and seconds of processor time by thread."""

    def __init__(self, pid):
        # What it wrote itself, and parts of files such as libraries, which the system may drop when it needs room.
        maps = open(f"/proc/{pid}/smaps_rollup").read()
        self.mb, self.files, self.rss = (int(maps.split(k)[1].split()[0]) / 1024 for k in ("Private_Dirty:", "Private_Clean:", "Rss:"))
        self.at, self.cpu = time.time(), {}
        for t in os.listdir(f"/proc/{pid}/task"):
            name, rest = open(f"/proc/{pid}/task/{t}/stat").read().split(" (", 1)[1].rsplit(") ", 1)
            v = rest.split()
            self.cpu[name] = self.cpu.get(name, 0) + (int(v[11]) + int(v[12])) / os.sysconf("SC_CLK_TCK")

    def since(self, old):
        by = {k: 100 * (v - old.cpu.get(k, 0)) / (self.at - old.at) for k, v in self.cpu.items()}
        return f"{sum(by.values()):.1f} % of a core, " + " ".join(f"{k} {v:.1f}" for k, v in sorted(by.items(), key=lambda x: -x[1])[:4])


async def eyes(url, port=17898):
    """The client itself, from "live" in the sidebar to a picture of 1080p, and what that costs. NYXR_BIN names another build."""
    d = tempfile.mkdtemp()
    os.mkdir(d + "/nyxr")
    open(d + "/nyxr/config.toml", "w").write(f'instance = "http://127.0.0.1:{port}"\nnoise_removal = false\necho_removal = false\n')
    second = "wait 1000\n"
    steps = ["press Voice(\n" + second * 11, "press Watch(\n" + second * 11, "size 1920 1080\npress WatchFull(true\n" + second * 9 + "watching large\nshot shown.png\n",
             "press StopWatching\nsize 1180 820\n" + "press Watch(\nwait 1500\npress StopWatching\nwait 200\n" * 4 + second * 9]
    start = "size 1180 820\nwait 300\npress Login\nwait 3000\nkey ctrl+k\ntype off\nkey enter\nwait 900\n"
    # Each step says when it begins.
    open(d + "/script", "w").write(start + "".join(f"watching step\n{s}" for s in steps) + "watching step\n")
    mock = subprocess.Popen([os.environ.get("MOCK_PYTHON", "/usr/bin/python3"), ROOT + "/tests/mock_server.py", "--port", str(port), "--voice", url, KEY, SECRET], stdout=subprocess.PIPE)
    SERVERS.append(mock)
    mock.stdout.readline()
    env = {**os.environ, "XDG_CONFIG_HOME": d, "XDG_CACHE_HOME": d}
    app = subprocess.Popen([os.environ.get("NYXR_BIN", ROOT + "/target/debug/nyxr"), "--script", d + "/script"], env=env, cwd=d, stdout=open(d + "/out", "w"))
    steps_done = lambda: open(d + "/out").read().count("log watching step")

    async def step(n):
        while steps_done() < n and app.poll() is None:
            await asyncio.sleep(0.1)

    await step(1)
    log = []
    while not log:
        await asyncio.sleep(0.25)
        log = [x[2]["channel_id"] for x in json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/log")) if x[:2] == ["WS", 4]]
    # This one is "live" in the fake Fluxer.
    peer = Sharer(url, log[0], "user_1003_c1003", "the-room-key", 700)
    await peer.start()
    await peer.share(H264, 1920, 1080)
    seen = []
    for n, name in enumerate(["in the call", "in the chat", "filling 1920x1080", "closed again"]):
        await step(n + 1)
        # Until it has settled.
        await asyncio.sleep(11 if n == 3 else 4)
        a = Cost(app.pid)
        await asyncio.sleep(4)
        b = Cost(app.pid)
        seen.append(b.mb)
        print(f"     {name}: {b.mb:.1f} MB and {b.files:.1f} MB of files, {b.since(a)}")
    await asyncio.to_thread(app.wait, 20)
    out = open(d + "/out").read()
    check("the whole client: shows a screen", "log watching large: Playing 1920x1080" in out, out.strip())
    # The library stays loaded, which takes most of this.
    check("the whole client: gives the memory back", seen[3] - seen[0] < 8, f"{seen[3] - seen[0]:+.1f} MB")
    if "-v" in sys.argv:
        shutil.copy(d + "/shown.png", tempfile.gettempdir() + "/nyxr-shown.png")
    await peer.stop()
    shutil.rmtree(d)


H264, VP8 = rtc.VideoCodec.H264, rtc.VideoCodec.VP8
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
    # There are other tests too, and their order changes.
    made = [json.loads(l) for l in build.stdout.splitlines()]
    exe = next(m["executable"] for m in made if m.get("executable") and m["profile"]["test"] and m["target"]["kind"] == ["bin"])
    ssl = certificate()
    _, other = serve(sys.argv[1], 17880), serve(sys.argv[1], 17890)
    serve(sys.argv[1], 17870, ssl)
    url = "ws://127.0.0.1:17880"
    case = functools.partial
    cases = [case(talk, exe, url, None), case(talk, exe, url, "a-secret-of-the-room"), case(stranger, exe, url), case(whole, url),
             case(around, exe, url, "without UDP", 1, NYXR_SHUT="udp"),
             case(around, exe, "ws://127.0.0.1:17870", "only TLS", 3, NYXR_SHUT="udp tcp", NYXR_ROOT=ssl + "/cert", NYXR_RELAY_PORT="17873"),
             case(stage, exe, url), case(key, exe, url), case(restart, exe, 17890, other),
             case(film, exe, url, "h264", H264, None), case(film, exe, url, "h264 locked", H264, "s"),
             case(film, exe, url, "vp8 locked", VP8, "s"), case(film, exe, url, "h264 with losses", H264, "s", NYXR_LOSE="4"),
             case(eyes, url), case(sending, exe, url, None), case(sending, exe, url, "s"), case(cameras, exe, url)]
    # -o NAME runs one of them.
    one = sys.argv[sys.argv.index("-o") + 1] if "-o" in sys.argv else None
    try:
        # Not all at once: a computer that is too busy sounds bad.
        for some in (cases[:4], cases[4:9], cases[9:13], cases[13:14], cases[14:15], cases[15:16], cases[16:]):
            await asyncio.gather(*[c() for c in some if one in (None, c.func.__name__)])
    finally:
        for p in SERVERS:
            p.kill()
        shutil.rmtree(ssl)
    sys.exit(1 if BAD else 0)


if __name__ == "__main__":
    asyncio.run(main())
