"""Run python3 tests/pdf-images.py --binary <qimo> on macOS with Poppler installed."""
import argparse
import hashlib
import json
import sqlite3
import struct
import subprocess
import tempfile
import zipfile
import zlib
from pathlib import Path
from urllib.parse import quote

ROOT = Path(__file__).resolve().parents[1]
FLAG = "--qimo-export-worker"


def photo():
    # The entire red border must be absent, even from extracted PDF objects.
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))

    header = struct.pack(">2I5B", 96, 64, 8, 2, 0, 0, 0)
    red, green, blue = b"\xff\0\0", b"\0\xff\0", b"\0\0\xff"
    border = b"\0" + red * 96
    middle = b"\0" + red * 12 + green * 36 + blue * 36 + red * 12
    pixels = border * 8 + middle * 32 + border * 24
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
            + chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b""))


def verify(binary, root):
    assert FLAG.encode() in binary.read_bytes()
    image = photo()
    card = quote(json.dumps({
        "src": "qimo://localhost/images/1", "width": 32, "showTitle": True,
        "title": "Caption 42", "rotation": 90, "crop": [0.125, 0.125, 0.875, 0.625],
    }))
    body = f'<p><card type="inline" name="image" value="data:{card}"></card></p>'
    database = root / "fixture.db"
    with sqlite3.connect(database) as db:
        db.executescript((ROOT / "src-tauri/src/schema.sql").read_text())
        db.execute("INSERT INTO knowledge_base(name) VALUES ('Test')")
        db.execute("INSERT INTO image(sha256,mime_type,data) VALUES (?,'image/png',?)",
                   (hashlib.sha256(image).digest(), image))
        db.execute("INSERT INTO document(id,base_id,title,updated_at) VALUES (1,1,'Photo',1)")
        db.execute("INSERT INTO document_body(document_id,content_lake,plain_text) VALUES (1,?,'')", (body,))
    db.close()
    for fmt, single in [("pdf", True), ("pdf", False), ("folder", False), ("zip", False)]:
        stage = root / ("single" if single else fmt)
        stage.mkdir()
        job = dict(database=str(database), stage=str(stage), format=fmt, layout="shared",
                   id=1, name="Photo", single=single)
        with subprocess.Popen([binary, FLAG], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as proc:
            proc.stdin.write(json.dumps(job) + "\n")
            proc.stdin.flush()
            events = [json.loads(line) for line in proc.stdout]
            assert proc.wait() == 0 and "Ok" in events[-1]["Finished"], events[-1:]

        result = stage / "result"
        assert list(stage.iterdir()) == [result]
        if fmt == "folder":
            assert (result / "images/1.png").read_bytes() == image
            continue
        if fmt == "zip":
            with zipfile.ZipFile(result) as archive:
                assert archive.read("Photo/images/1.png") == image
            continue
        pdf = result / "Photo.pdf"
        assert b"Caption 42" in subprocess.check_output(["pdftotext", pdf, "-"])
        subprocess.run(["pdfimages", pdf, stage / "photo"], check=True)
        objects = list(stage.glob("photo-*.ppm"))
        assert len(objects) == 1, objects
        fmt, size, depth, data = objects[0].read_bytes().split(b"\n", 3)
        assert (fmt, size, depth) == (b"P6", b"32 72", b"255"), size
        # After a counterclockwise turn, blue is above green.
        assert max(data[0::3]) < 12
        assert min(data[2:len(data)//2:3]) > 243 and min(data[len(data)//2+1::3]) > 243
        assert list(result.iterdir()) == [pdf]
    print("PDF crop, rotation, caption, temporary file cleanup and original Markdown image bytes verified")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, default=ROOT / "src-tauri/target/release/qimo")
    with tempfile.TemporaryDirectory(prefix="qimo-pdf-image-") as temp:
        verify(parser.parse_args().binary, Path(temp))
