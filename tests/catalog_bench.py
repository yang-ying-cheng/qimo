"""Isolated synthetic SQLite catalog test, no access to the Qimo library."""
from pathlib import Path
import json
import math
import sqlite3
import statistics
import tempfile
import time

columns = "id, base_id, parent_id, title, sort_order, deleted_at, trash_root_id, last_opened_at"
with tempfile.TemporaryDirectory() as directory:
    db = sqlite3.connect(str(Path(directory) / "synthetic.db"))
    db.executescript("""
        CREATE TABLE document (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            base_id INTEGER NOT NULL, parent_id INTEGER, title TEXT NOT NULL,
            sort_order INTEGER NOT NULL, deleted_at INTEGER, trash_root_id INTEGER,
            last_opened_at INTEGER
        );
        CREATE INDEX document_tree ON document(base_id, parent_id, sort_order);
    """)
    db.executemany("INSERT INTO document(base_id, title, sort_order, last_opened_at) VALUES (?,?,?,?)",
                   ((1+i//10000, f"项目会议记录与技术方案 {i+1:06d}", i%10000, 1700000000000+i)
                    for i in range(100000)))
    db.commit()

    def measure(title, sql):
        print(title, db.execute("EXPLAIN QUERY PLAN " + sql).fetchall())
        query_times, total_times = [], []
        for i in range(21):
            start=time.perf_counter_ns()
            rows=db.execute(sql).fetchall()
            read=time.perf_counter_ns()
            size=len(json.dumps(rows,ensure_ascii=False,separators=(',',':')).encode())
            finish=time.perf_counter_ns()
            if i > 0:
                query_times.append((read-start)/1e6)
                total_times.append((finish-start)/1e6)
            del rows
        def summary(x):
            return (round(statistics.median(x),3),round(sorted(x)[math.ceil(.95*len(x))-1],3))
        print(title, 'bytes',size,'query (median,p95) ms',summary(query_times),'query+JSON ms',summary(total_times))

    print('SQLite', sqlite3.sqlite_version)
    measure('all', f"SELECT {columns} FROM document ORDER BY sort_order, id")
    measure('page', f"SELECT {columns} FROM document WHERE base_id=1 AND parent_id IS NULL AND deleted_at IS NULL ORDER BY sort_order,id LIMIT 80")
    db.execute("CREATE INDEX recent ON document(last_opened_at DESC,id DESC) WHERE deleted_at IS NULL AND last_opened_at IS NOT NULL")
    measure('recent', f"SELECT {columns} FROM document WHERE deleted_at IS NULL AND last_opened_at IS NOT NULL ORDER BY last_opened_at DESC,id DESC LIMIT 30")
    db.close()
