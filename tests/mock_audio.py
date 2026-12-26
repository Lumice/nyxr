"""A short generated tone and the two kinds of audio attachment."""
import base64
import io
import math
import struct
import wave


def file(seconds=6):
    buf = io.BytesIO()
    with wave.open(buf, "wb") as w:
        w.setparams((1, 2, 8000, 0, "NONE", ""))
        w.writeframes(b"".join(struct.pack("<h", int(3000 * math.sin(i * 0.3))) for i in range(8000)) * seconds)
    return buf.getvalue()


def messages(base, snow, message, cid, users):
    for i, name in enumerate(("voice.wav", "test.wav", "other.flac")):
        url = f"{base}/files/{name}"
        a = dict(id=snow(), filename=name, url=url, proxy_url=url, size=96044,
                 content_type="audio/flac" if i == 2 else "audio/wav", duration="6", waveform=None)
        if i == 0:
            a["waveform"] = base64.b64encode(bytes([6, 40, 128, 99, 213, 230, 64, 34, 180, 90] * 6)).decode()
        yield message(cid, users[i + 1], "", 0, flags=8192 if i == 0 else 0, attachments=[a])


recording = b""


def received(base, snow, body):
    """Check that the multipart file and the declared waveform agree."""
    assert body["flags"] == 8192 and not body.get("content")
    a, = body["attachments"]
    assert a["id"] == 0 and body["_files"] == [(a["filename"], len(recording))]
    assert recording.startswith(b"OggS") and recording[28:36] == b"OpusHead"
    start = recording.rindex(b"OggS")
    assert recording[start + 5] == 4
    samples = struct.unpack_from("<Q", recording, start + 6)[0] - struct.unpack_from("<H", recording, 38)[0]
    assert samples >= 24000 and a["duration"] == (samples + 24000) // 48000
    wave = base64.b64decode(a["waveform"], validate=True)
    assert len(wave) == min(256, math.ceil(samples / 4800)) and max(wave) == 255
    url = base + "/files/voice-message.ogg"
    return dict(a, id=snow(), size=len(recording), url=url, proxy_url=url, content_type="audio/ogg")
