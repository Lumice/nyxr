"""The presigned upload service for the uploads tour."""
import re
import sys
import time

S = sys.modules["__main__"]
PART = 10 << 20
attempt = 0
received = []
finished = False


def put(handler):
    if handler.headers.get("Authorization") or handler.headers.get("X-Fluxer-Features"):
        S.LOG.append("API headers on a storage PUT")
    _, _, number, index, part = handler.path.split("/")
    size = int(handler.headers["Content-Length"])
    expected = (1 << 20 if part == "11" else PART) if index == "0" else 4
    if size != expected or handler.headers.get("Content-Type") != "application/octet-stream":
        S.LOG.append("wrong part length or type")
    # Leave time for the tour to paint and save the progress picture before Cancel.
    if part == "2":
        time.sleep(4 if number == "1" else 1)
    left = size
    while left:
        data = handler.rfile.read(min(65536, left))
        if not data:
            return
        if left == size and (data[0] != int(part) if index == "0" else data != b"note"):
            S.LOG.append("wrong file offset")
        left -= len(data)
    received.append((int(index), int(part)))
    S.LOG.append(["PUT", handler.path, {"size": size}])
    handler.out(b"")


def rest(path, body):
    global attempt, finished
    if re.fullmatch(r"/channels/\d+/attachments", path):
        attempt += 1
        received.clear()
        plans = []
        for i, a in enumerate(body["attachments"]):
            assert a["id"] == str(i) and a["file_size"] == (101 << 20 if i == 0 else 4)
            url = f"{S.BASE}/store/{attempt}/{i}/"
            plan = dict(a, id=i, upload_filename=f"key{i}", content_type="application/octet-stream")
            if i == 0:
                plan.update(upload_mode="multipart", upload_id=f"job{attempt}", part_size=PART,
                            parts=[{"part_number": n, "upload_url": url + str(n)} for n in range(1, 12)])
            else:
                plan.update(upload_mode="singlepart", upload_url=url + "1")
            plans.append(plan)
        return {"attachments": plans[::-1]}, 200
    if re.fullmatch(r"/channels/\d+/attachments/(complete|abort)", path):
        assert body["uploads"] == [{"upload_filename": "key0", "upload_id": f"job{attempt}"}]
        if path.endswith("complete"):
            if attempt != 2 or sorted(received) != [(0, n) for n in range(1, 12)] + [(1, 1)]:
                # A dropped request alone can look like a successful cancellation.
                S.LOG.append(f"unexpected completion of upload {attempt}, parts {received}")
                return {"message": "Unexpected upload completion"}, 400
            finished = True
        else:
            assert attempt == 1
        return {"uploads": [{"upload_filename": "key0"}]}, 200
    if path.endswith("/threads"):
        assert "_files" not in body
        body = body["message"]
    if path.endswith(("/messages", "/threads")):
        assert finished and "_files" not in body
        for i, a in enumerate(body["attachments"]):
            assert a["upload_filename"] == f"key{i}" and a["file_size"] == (101 << 20 if i == 0 else 4)
            assert a["content_type"] == "application/octet-stream"
