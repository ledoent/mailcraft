#!/usr/bin/env python3
# SPDX-FileCopyrightText: MailCraft contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Compare two independent readings of one .pst file, folder by folder.

    python3 -I crosscheck.py <mailcraft-import-report.json> <readpst-export-dir> [out.csv]

MailCraft's import report says, per folder, how many items it found, brought in
and left out (with why). readpst wrote one file per item into a folder tree.
Where the counts agree, two unrelated readers saw the same items; where they
don't, the row says so and the analyst looks. Exit status 0 when every folder
agrees, 1 when any differs.
"""

import csv
import json
import sys
from collections import Counter
from pathlib import Path


def readpst_counts(root: Path) -> Counter:
    counts = Counter()
    for p in root.rglob("*"):
        if p.is_file():
            rel = p.parent.relative_to(root)
            counts["/".join(rel.parts)] += 1
    return counts


def best_mapping(rp: Counter, mc_paths: set) -> Counter:
    """readpst puts everything under the file's top folder (its display name); MailCraft doesn't.
    Use whichever reading (as is, or without the first folder) matches more of MailCraft's paths."""
    stripped = Counter()
    for path, n in rp.items():
        parts = path.split("/")
        stripped["/".join(parts[1:])] += n
    as_is = sum(1 for p in rp if p in mc_paths)
    without_top = sum(1 for p in stripped if p in mc_paths)
    return stripped if without_top > as_is else rp


def main():
    if len(sys.argv) not in (3, 4):
        sys.exit("usage: crosscheck.py <report.json> <readpst-export-dir> [out.csv]")
    report = json.loads(Path(sys.argv[1]).read_text())
    rp_raw = readpst_counts(Path(sys.argv[2]))
    mc = {f["path"]: f for f in report.get("folders", [])}
    rp = best_mapping(rp_raw, set(mc))

    rows, differ = [], 0
    for path in sorted(set(mc) | set(rp)):
        f = mc.get(path, {})
        found = f.get("found")
        n = rp.get(path, 0)
        if found is None:
            status = "only readpst"
        elif found == n:
            status = "agree"
        else:
            status = "DIFFER"
        if status != "agree" and (found or n):
            differ += 1
        elif status != "agree":
            status = "agree (both empty)"
        rows.append([path or "(top)", found if found is not None else "", f.get("added", ""), f.get("leftOut", ""), n, status])

    header = ["Folder", "MailCraft found", "MailCraft imported", "MailCraft left out", "readpst files", "Status"]
    w = [max(len(str(r[i])) for r in rows + [header]) for i in range(len(header))]
    for r in [header] + rows:
        print("  ".join(str(v).ljust(w[i]) for i, v in enumerate(r)))
    print()
    print(f"MailCraft: found {report.get('found')}, imported {report.get('added')}, left out {report.get('leftOut')}, "
          f"damage {len(report.get('damage', []))}; readpst: {sum(rp_raw.values())} files")
    for item in report.get("leftOutItems", []):
        print(f"  left out by MailCraft: [{item.get('folder')}] {item.get('what')}: {item.get('why')}")
    for d in report.get("damage", []):
        print(f"  damage MailCraft met: {d}")
    if report.get("leftOutMore") or report.get("foldersMore"):
        print("  (the report lists more than it shows: see the full report file beside the mailbox)")
    print(f"\n{'ALL FOLDERS AGREE' if differ == 0 else f'{differ} FOLDER(S) DIFFER: look before relying on either reader'}")

    if len(sys.argv) == 4:
        with open(sys.argv[3], "w", newline="") as fh:
            csv.writer(fh).writerows([header] + rows)
    sys.exit(0 if differ == 0 else 1)


if __name__ == "__main__":
    main()
