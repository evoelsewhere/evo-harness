"""Take an Evo database from schema 22 back to 21 (docs/features/evo-mates-team-work/spec.md, NFR-2).

Migration 0022 only adds `saved_items` (saved messages). Going back drops it
and its index, removes version 22 from `schema_migrations` and sets
`user_version` to 21, so an Evo built before saved messages opens the
database again. Every other table is left as it is. Saved items are lost
(the messages themselves stay in their conversations).

Close Evo first: the script refuses while the database has a write-ahead
log with data in it (``<path>-wal``), the sign of a running Evo. Dry run
(default) says what it would do; ``--apply`` copies the database to
``<path>.before-0022-downgrade`` (unless ``--no-backup``), then does it
inside one transaction and checks the database's integrity.

    python downgrade-0022.py <path to evo.db>
    python downgrade-0022.py <path to evo.db> --apply

Never run it on a database you have not backed up.
"""

from __future__ import annotations

import argparse
import os
import shutil
import sqlite3
import sys

TABLES = ["saved_items"]
INDEXES = ["saved_items_saved"]


def state(conn: sqlite3.Connection) -> tuple[int, int, dict[str, int]]:
    version = conn.execute("PRAGMA user_version").fetchone()[0]
    newest = conn.execute("SELECT COALESCE(MAX(version), 0) FROM schema_migrations").fetchone()[0]
    present = {
        name: conn.execute(f'SELECT COUNT(*) FROM "{name}"').fetchone()[0]
        for name in TABLES
        if conn.execute("SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?", (name,)).fetchone()
    }
    return version, newest, present


def downgrade(path: str, apply: bool, backup: bool) -> int:
    # sqlite3.connect would make an empty database at a mistyped path.
    if not os.path.isfile(path):
        print(f"refused: {path} is not a file")
        return 1
    wal = f"{path}-wal"
    if os.path.exists(wal) and os.path.getsize(wal) > 0:
        print(f"refused: {wal} has data; close Evo first")
        return 1
    conn = sqlite3.connect(path)
    try:
        version, newest, present = state(conn)
        rows = ", ".join(f"{name} {count}" for name, count in present.items()) or "no saved table"
        print(f"{path}: schema {version} (newest migration row {newest}); {rows}")
        if version != newest:
            print(f"refused: user_version {version} and schema_migrations ({newest}) disagree; check the database first")
            return 1
        if version < 22:
            print("nothing to do: the schema is older than 22")
            return 0
        if version > 22:
            print(f"refused: schema {version} is newer than 22; downgrade the later migrations first")
            return 1
        if not apply:
            print("dry run: would drop saved_items, remove version 22 and set user_version 21 (add --apply)")
            return 0
        if backup:
            conn.close()
            copy = f"{path}.before-0022-downgrade"
            shutil.copyfile(path, copy)
            print(f"backup: {copy}")
            conn = sqlite3.connect(path)
        conn.execute("BEGIN IMMEDIATE")
        for index in INDEXES:
            conn.execute(f'DROP INDEX IF EXISTS "{index}"')
        for table in TABLES:
            conn.execute(f'DROP TABLE IF EXISTS "{table}"')
        conn.execute("DELETE FROM schema_migrations WHERE version = 22")
        conn.execute("PRAGMA user_version = 21")
        conn.commit()
        ok = conn.execute("PRAGMA integrity_check").fetchone()[0]
        version, newest, present = state(conn)
        print(f"done: schema {version}, saved table {'left: ' + ', '.join(present) if present else 'gone'}, integrity {ok}")
        return 0 if ok == "ok" and version == 21 and newest == 21 and not present else 1
    finally:
        conn.close()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("db")
    parser.add_argument("--apply", action="store_true")
    parser.add_argument("--no-backup", action="store_true")
    args = parser.parse_args()
    sys.exit(downgrade(args.db, args.apply, not args.no_backup))


if __name__ == "__main__":
    main()
