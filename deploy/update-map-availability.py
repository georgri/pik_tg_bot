"""Publish the projects currently listed by /dump from the bot's SQLite inventory."""
import argparse
import json
import os
import sqlite3
import tempfile
from pathlib import Path


def available_projects(db):
    # Mirror Inventory::listed. PIK and A101 use a rolling hour. Other feeds
    # keep their last successful snapshot even if their upstream is offline.
    return [key for key, in db.execute("""
        SELECT p.key FROM projects p LEFT JOIN feed ON feed.source = p.source
        WHERE EXISTS (SELECT 1 FROM seen s WHERE s.project = p.key AND s.ts >
            COALESCE(CASE WHEN p.source NOT IN ('pik', 'a101')
                     THEN CAST(strftime('%s', feed.imported) AS INTEGER) - 1 END,
                     CAST(strftime('%s', 'now') AS INTEGER) - 3600))
        ORDER BY p.key
    """)]


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--db', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    with sqlite3.connect(args.db.resolve().as_uri() + '?mode=ro', uri=True) as db:
        keys = available_projects(db)
    with tempfile.NamedTemporaryFile('w', dir=args.output.parent, delete=False) as out:
        json.dump({'projects': keys}, out, separators=(',', ':'))
    os.chmod(out.name, 0o644)
    os.replace(out.name, args.output)
