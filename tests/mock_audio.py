"""A short generated tone and the two kinds of audio attachment."""
import base64
import io
import math
import struct
import wave


def file():
    buf = io.BytesIO()
    with wave.open(buf, "wb") as w:
        w.setparams((1, 2, 8000, 0, "NONE", ""))
        w.writeframes(b"".join(struct.pack("<h", int(3000 * math.sin(i * 0.3))) for i in range(48000)))
    return buf.getvalue()


def messages(base, snow, message, cid, users):
    for i, name in enumerate(("voice.wav", "test.wav", "other.flac")):
        url = f"{base}/files/{name}"
        a = dict(id=snow(), filename=name, url=url, proxy_url=url, size=96044,
                 content_type="audio/flac" if i == 2 else "audio/wav", duration="6", waveform=None)
        if i == 0:
            a["waveform"] = base64.b64encode(bytes([6, 40, 128, 99, 213, 230, 64, 34, 180, 90] * 6)).decode()
        yield message(cid, users[i + 1], "", 0, flags=8192 if i == 0 else 0, attachments=[a])
