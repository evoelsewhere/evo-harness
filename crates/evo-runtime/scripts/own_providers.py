"""Evo's own provider rows: the ones neither EvoFlux nor models.dev has.

They are written by hand in ``crates/evo-runtime/data/own_providers.json``.
``gen_provider_catalog.py`` copies them into every catalog it makes, so a new
run keeps them. After editing the file, this puts them into the catalog that
is there, without EvoFlux and without the network:

    python3 crates/evo-runtime/scripts/own_providers.py
"""

from __future__ import annotations

import json
from pathlib import Path

DATA = Path(__file__).resolve().parent.parent / "data"


def own_providers() -> list[dict]:
    return json.loads((DATA / "own_providers.json").read_text(encoding="utf-8"))


def with_own(rows: list[dict]) -> list[dict]:
    """``rows`` with Evo's own in place of any with the same id, after the
    other hand-maintained rows and before the models.dev long tail."""
    own = own_providers()
    ids = {row["id"] for row in own}
    rows = [row for row in rows if row["id"] not in ids]
    at = next((i for i, row in enumerate(rows) if row["source"] != "curated"), len(rows))
    return rows[:at] + own + rows[at:]


def write_catalog(document: dict, out: Path) -> None:
    out.write_text(json.dumps(document, ensure_ascii=False, separators=(",", ":")) + "\n", encoding="utf-8")


def main() -> None:
    out = DATA / "provider_catalog.json"
    document = json.loads(out.read_text(encoding="utf-8"))
    document["providers"] = with_own(document["providers"])
    write_catalog(document, out)
    print(f"{len(document['providers'])} providers -> {out.name}")


if __name__ == "__main__":
    main()
