"""Exercise the real macOS export worker with an isolated, synthetic SQLite book.

Run cargo build --release in src-tauri, then python3 tests/export-book.py.
Pass --large to also check ZIP64 with 100,000 notes. Requires Poppler for PDF checks.
"""
import argparse
import hashlib
import json
import resource
import sqlite3
import subprocess
import tempfile
import time
import unicodedata
import zipfile
from pathlib import Path
from urllib.parse import quote

ROOT = Path(__file__).resolve().parents[1]
BOOK = "城市漫步"
FLAG = "--qimo-export-worker"


def setup(root, large):
    path = root / "test.db"
    image = (ROOT / "tests/fixtures/note-512.png").read_bytes()
    db = sqlite3.connect(path)
    try:
        db.executescript((ROOT / "src-tauri/src/schema.sql").read_text())
        db.executescript((ROOT / "src-tauri/src/attachments.sql").read_text())
        db.execute("INSERT INTO knowledge_base(name) VALUES (?)", (BOOK,))
        db.execute("INSERT INTO image(sha256,mime_type,data) VALUES (?,'image/png',?)",
                   (hashlib.sha256(image).digest(), image))
        data = "测试材料".encode()
        key = hashlib.sha256(data).hexdigest()
        db.execute("INSERT INTO attachment(sha256,name) VALUES (?,'出发清单.txt')", (key,))
        db.execute("INSERT INTO attachment_chunk(attachment_id,data) VALUES (1,?)", (data,))
        db.executemany("INSERT INTO document(id,base_id,parent_id,title,updated_at) VALUES (?,1,?,?,1)",
                       [(1, None, "周末"), (2, 1, "公园走访"), (3, 2, "沿河找书店")])
        card = quote(json.dumps({"src": "qimo://localhost/images/1", "width": 200}))
        first = f'''<!doctype lake><p>从东门出发，沿河向西走。</p><h2>路线安排</h2>
            <table><tr><th>地点</th><th>时间</th></tr><tr><td>书店</td><td>下午两点</td></tr></table>
            <p><card name="image" type="inline" value="data:{card}"></card></p>
            <p><a href="https://qimo.invalid/attachments/{key}">出发清单</a></p>
            <blockquote>记得带上相机。</blockquote>'''
        second = "<p>采访记录</p>" * 150 + "<p>记录结束</p>"
        db.executemany("INSERT INTO document_body(document_id,content_lake,plain_text) VALUES (?,?,'')",
                       [(2, first), (3, second)])
        if large:
            db.execute("INSERT INTO knowledge_base(name) VALUES ('规模测试')")
            db.executemany("INSERT INTO document(id,base_id,title,updated_at) VALUES (?,2,?,1)",
                           ((n, f"笔记{n}") for n in range(4, 100004)))
            db.execute("""INSERT INTO document_body(document_id,content_lake,plain_text)
                       SELECT id,'<p>正文</p><img src="qimo://localhost/images/1">','正文'
                       FROM document WHERE base_id=2""")
        db.commit()
    finally:
        db.close()
    return path, image


def run(binary, root, db, fmt, book=1):
    stage = root / (fmt + str(book))
    stage.mkdir()
    request = dict(database=str(db), id=book, layout="shared", format=fmt, name=BOOK, stage=str(stage))
    start = time.monotonic()
    with subprocess.Popen([binary, FLAG], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as worker:
        worker.stdin.write(json.dumps(request) + "\n")
        worker.stdin.flush()
        events = [json.loads(line) for line in worker.stdout]
        assert worker.wait() == 0, events[-1:]
    elapsed = time.monotonic() - start
    assert "Ok" in events[-1]["Finished"], events[-1]
    result = events[-1]["Finished"]["Ok"]
    assert events[0]["Progress"]["done"] == 0
    assert events[-2]["Progress"] == result
    assert result["done"] == result["total"] == (2 if book == 1 else 100000)
    assert result["images"] == 1
    assert result["attachments"] == (1 if book == 1 else 0)
    peak = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss / 2**20
    print(f"{fmt} {result['done']} notes, {elapsed:.3f}s, max child RSS so far {peak:.1f} MiB")
    assert list(stage.iterdir()) == [stage / "result"]
    return stage / "result"


def verify(binary, root, large):
    # Refuse to launch a pre-export app which would start the normal workspace.
    assert FLAG.encode() in binary.read_bytes()
    db, image = setup(root, large)
    before = hashlib.sha256(db.read_bytes()).digest()
    if large:
        archive = run(binary, root, db, "zip", 2)
        with zipfile.ZipFile(archive) as z:
            assert len(z.infolist()) == 100003
            assert z.getinfo(f"{BOOK}/.qimo-catalog.v1.jsonl").file_size > 0
            assert z.read(f"{BOOK}/images/1.png") == image
            assert b"images/1.png" in z.read(f"{BOOK}/笔记100003.md")
    folder = run(binary, root, db, "folder")
    packed = run(binary, root, db, "zip")
    assert (folder / "images/1.png").read_bytes() == image
    with zipfile.ZipFile(packed) as z:
        for file in folder.rglob("*"):
            if file.is_file():
                assert z.read(f"{BOOK}/{file.relative_to(folder)}") == file.read_bytes()
    pdf = run(binary, root, db, "pdf")
    assert (pdf / "attachments/出发清单.txt").read_text() == "测试材料"
    assert not (pdf / "images").exists()
    first = pdf / "周末/公园走访.pdf"
    second = pdf / "周末/公园走访/沿河找书店.pdf"
    images = subprocess.check_output(["pdfimages", "-list", first], text=True)
    assert any(line.split()[3:5] == ["512", "512"] for line in images.splitlines()[2:]), images
    urls = subprocess.check_output(["pdfinfo", "-url", first], text=True)
    assert "file://" not in urls, urls
    # Quartz may map e.g. 走 to the equivalent Kangxi radical in ToUnicode.
    text = unicodedata.normalize("NFKC", subprocess.check_output(["pdftotext", first, "-"], text=True))
    assert "公园走访" in text and "出发清单" in text and "书店" in text, text
    text = unicodedata.normalize("NFKC", subprocess.check_output(["pdftotext", second, "-"], text=True))
    assert text.count("\f") > 1 and "记录结束" in text
    assert hashlib.sha256(db.read_bytes()).digest() == before
    print("Offline hierarchy, original bytes, embedded image, CJK and pagination verified")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, default=ROOT / "src-tauri/target/release/qimo")
    parser.add_argument("--large", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="qimo-test-export-") as temporary:
        verify(args.binary, Path(temporary), args.large)
