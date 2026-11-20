#!/usr/bin/env python3
"""Generate or verify small synthetic CoreProtect history for offline importer rehearsals."""
import argparse
import hashlib
import json
from pathlib import Path
import sqlite3


def fingerprint(path):
    digest = hashlib.sha256()
    with path.open('rb') as source:
        for chunk in iter(lambda: source.read(1 << 20), b''):
            digest.update(chunk)
    return digest.hexdigest()


def contents(connection, table):
    digest = hashlib.sha256()
    count = 0
    for row in connection.execute(f'SELECT rowid,* FROM {table} ORDER BY rowid'):
        serial = [dict(blob=v.hex()) if isinstance(v, bytes) else v for v in row]
        digest.update(json.dumps(serial, separators=(',', ':'), ensure_ascii=False).encode())
        digest.update(b'\n')
        count += 1
    return dict(rows=count, sha256=digest.hexdigest())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=['prepare', 'verify'])
    parser.add_argument('directory', type=Path)
    parser.add_argument('--rows', type=int, default=25000)
    args = parser.parse_args()
    root = args.directory.resolve()
    if args.action == 'prepare':
        if not 1 <= args.rows <= 1000000:
            parser.error('--rows must be 1..1000000')
        root.mkdir(parents=True, exist_ok=False)
        source = root / 'synthetic-source.db'
        with sqlite3.connect(source) as connection:
            connection.executescript((Path(__file__).resolve().parents[1] / 'schema.sql').read_text())
            connection.executescript("INSERT INTO co_user VALUES(17,1700000000,'SyntheticTester','f3d28cb0-7225-3454-b7c6-3b3ddacb0b8e');INSERT INTO co_world VALUES(11,'world');INSERT INTO co_material_map VALUES(731,'minecraft:oak_stairs');INSERT INTO co_material_map VALUES(732,'minecraft:diamond_sword');INSERT INTO co_blockdata_map VALUES(91,'facing=west');")
            connection.executemany("INSERT INTO co_block VALUES(?,17,11,?,70,3,731,0,NULL,CAST('91' AS BLOB),?,0)", ((1700000000 + i, i % 100, i % 2) for i in range(args.rows)))
            metadata = (Path(__file__).resolve().parents[1] / 'tests/fixtures/item-meta.bin').read_bytes()
            connection.executemany('INSERT INTO co_item VALUES(?,17,11,1,70,3,732,?,1,2,0)', ((1700000000 + i, metadata) for i in range(min(args.rows, 1000))))
        with sqlite3.connect(f'file:{source}?mode=ro', uri=True) as connection:
            tables = [r[0] for r in connection.execute("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")]
            expected = {table: contents(connection, table) for table in tables}
        (root / 'expected.json').write_text(json.dumps(dict(source_sha256=fingerprint(source), tables=expected), indent=2) + '\n')
        print(json.dumps(dict(source=str(source), bytes=source.stat().st_size, rows=args.rows)))
    else:
        source, destination = root / 'synthetic-source.db', root / 'synthetic-import.db'
        expected = json.loads((root / 'expected.json').read_text())
        if fingerprint(source) != expected['source_sha256']:
            raise SystemExit('FAIL: synthetic source bytes changed')
        with sqlite3.connect(f'file:{destination}?mode=ro', uri=True) as connection:
            for table, wanted in expected['tables'].items():
                if contents(connection, table) != wanted:
                    raise SystemExit(f'FAIL: table mismatch {table}')
            incomplete = connection.execute('SELECT COUNT(*) FROM co_horizon_import WHERE complete=0').fetchone()[0]
            if incomplete:
                raise SystemExit('FAIL: import checkpoints remain incomplete')
        print('PASS: all original rowids, values and metadata BLOBs match; source SHA-256 unchanged')


if __name__ == '__main__':
    main()
