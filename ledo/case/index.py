#!/usr/bin/env python3
# SPDX-FileCopyrightText: MailCraft contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Build a review spreadsheet from a readpst export (one .eml file per message).

    python3 -I index.py <export-dir> <out.xlsx>

Every message becomes a row: where it was, when, who, subject, its attachments
(names and SHA-256, hashed in memory, never written out), the web domains its
body links to, and an "open" link to its .eml file. Review columns (Relevant,
Tag, Notes, Reviewed by, Reviewed on) are left for the reviewer.

The messages are evidence and hostile: nothing in them is run or fetched, a
message that won't parse becomes a row saying so, and text that would read as a
spreadsheet formula is stored as plain text.
"""

import datetime
import email
import email.parser
import email.policy
import email.utils
import hashlib
import re
import sys
from collections import Counter
from pathlib import Path

from openpyxl import Workbook
from openpyxl.cell.cell import ILLEGAL_CHARACTERS_RE
from openpyxl.styles import Font
from openpyxl.worksheet.datavalidation import DataValidation

MAX_CELL = 32_000  # Excel's limit is 32,767 characters a cell
URL_RE = re.compile(r"""https?://([A-Za-z0-9.-]+)""", re.IGNORECASE)
MESSAGE_SUFFIXES = {".eml"}


def text(value, limit=MAX_CELL):
    """A cell's text: no control characters, capped."""
    if value is None:
        return ""
    s = ILLEGAL_CHARACTERS_RE.sub("", str(value))
    return s if len(s) <= limit else s[: limit - 1] + "…"


def put(ws, row, col, value, hyperlink=None):
    """Write a value; a string that starts like a formula stays a string."""
    cell = ws.cell(row=row, column=col, value=value)
    if isinstance(value, str) and value[:1] in ("=", "+", "-", "@"):
        cell.data_type = "s"
    if hyperlink:
        cell.hyperlink = hyperlink
        cell.font = Font(color="0563C1", underline="single")
    return cell


def when(msg):
    raw = msg.get("Date")
    if not raw:
        return ""
    try:
        dt = email.utils.parsedate_to_datetime(str(raw))
        if dt.tzinfo is not None:
            dt = dt.astimezone(datetime.timezone.utc)
            return dt.strftime("%Y-%m-%d %H:%M:%S UTC")
        return dt.strftime("%Y-%m-%d %H:%M:%S (no zone)")
    except (TypeError, ValueError, IndexError, OverflowError):
        return text(raw, 200)


def header(msg, name):
    try:
        return text(msg.get(name, ""), 4000)
    except Exception as e:  # a malformed header must not stop the index
        return f"(unreadable header: {type(e).__name__})"


def walk(msg):
    """Attachments (name, type, size, sha256) and linked domains, from every part."""
    attachments, domains = [], Counter()
    for part in msg.walk():
        if part.is_multipart():
            continue
        try:
            disposition = part.get_content_disposition()
            filename = part.get_filename()
            ctype = part.get_content_type()
            if disposition == "attachment" or filename:
                payload = part.get_payload(decode=True) or b""
                attachments.append((text(filename or "(no name)", 500), ctype, len(payload), hashlib.sha256(payload).hexdigest()))
            elif ctype in ("text/plain", "text/html"):
                body = part.get_payload(decode=True) or b""
                for m in URL_RE.finditer(body.decode("utf-8", "replace")):
                    domains[m.group(1).lower().rstrip(".")] += 1
        except Exception as e:
            attachments.append((f"(unreadable part: {type(e).__name__})", "", 0, ""))
    return attachments, domains


def main():
    if len(sys.argv) != 3:
        sys.exit("usage: index.py <export-dir> <out.xlsx>")
    root = Path(sys.argv[1]).resolve()
    out = Path(sys.argv[2])
    if not root.is_dir():
        sys.exit(f"not a directory: {root}")
    if out.exists():
        sys.exit(f"refusing to overwrite {out} (it may hold review notes)")

    files = sorted(p for p in root.rglob("*") if p.is_file())
    messages = [p for p in files if p.suffix.lower() in MESSAGE_SUFFIXES]
    others = Counter(p.suffix.lower() or "(none)" for p in files if p.suffix.lower() not in MESSAGE_SUFFIXES)

    wb = Workbook()
    ws = wb.active
    ws.title = "Messages"
    cols = ["#", "Open", "Folder", "Date", "From", "To", "Cc", "Bcc", "Subject", "Message-ID", "In-Reply-To",
            "Attachments", "Attachment names", "Linked domains", "Size", "File SHA-256",
            "Relevant", "Tag", "Notes", "Reviewed by", "Reviewed on"]
    for i, name in enumerate(cols, 1):
        put(ws, 1, i, name).font = Font(bold=True)

    wa = wb.create_sheet("Attachments")
    for i, name in enumerate(["#", "Folder", "Subject", "File name", "Type", "Size", "SHA-256"], 1):
        put(wa, 1, i, name).font = Font(bold=True)

    parser = email.parser.BytesParser(policy=email.policy.default)
    folders, errors, arow = Counter(), 0, 2
    for n, path in enumerate(messages, 1):
        r = n + 1
        rel_folder = str(path.parent.relative_to(root)) if path.parent != root else ""
        folders[rel_folder] += 1
        data = path.read_bytes()
        put(ws, r, 1, n)
        put(ws, r, 2, "open", hyperlink=path.as_uri())
        put(ws, r, 3, text(rel_folder, 1000))
        put(ws, r, 15, len(data))
        put(ws, r, 16, hashlib.sha256(data).hexdigest())
        try:
            msg = parser.parsebytes(data)
        except Exception as e:
            errors += 1
            put(ws, r, 9, f"(could not parse: {type(e).__name__})")
            continue
        put(ws, r, 4, when(msg))
        for col, name in ((5, "From"), (6, "To"), (7, "Cc"), (8, "Bcc"), (9, "Subject"), (10, "Message-ID"), (11, "In-Reply-To")):
            put(ws, r, col, header(msg, name))
        attachments, domains = walk(msg)
        put(ws, r, 12, len(attachments))
        put(ws, r, 13, text("; ".join(a[0] for a in attachments)))
        put(ws, r, 14, text(", ".join(d for d, _ in domains.most_common(25))))
        for name, ctype, size, sha in attachments:
            for col, v in enumerate([n, text(rel_folder, 1000), header(msg, "Subject"), name, ctype, size, sha], 1):
                put(wa, arow, col, v)
            arow += 1

    last = len(messages) + 1
    relevant = DataValidation(type="list", formula1='"Yes,No,Maybe"', allow_blank=True)
    ws.add_data_validation(relevant)
    relevant.add(f"Q2:Q{max(last, 2)}")
    ws.freeze_panes = "D2"
    ws.auto_filter.ref = f"A1:U{last}"
    for col, width in zip("ABCDEFGHIJKLMNOPQRSTU", (6, 6, 28, 22, 30, 30, 20, 12, 50, 30, 20, 6, 40, 40, 10, 20, 9, 14, 40, 14, 14)):
        ws.column_dimensions[col].width = width
    wa.freeze_panes = "A2"
    wa.auto_filter.ref = f"A1:G{max(arow - 1, 1)}"

    ss = wb.create_sheet("Summary")
    rows = [("Export folder", str(root)),
            ("Indexed (UTC)", datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d %H:%M:%S")),
            ("Messages (.eml)", len(messages)),
            ("Messages that could not be parsed", errors),
            ("Attachments", arow - 2)]
    rows += [(f"Other files {ext}", count) for ext, count in sorted(others.items())]
    rows += [("", "")] + [(f"Folder: {f or '(top)'}", c) for f, c in sorted(folders.items())]
    for i, (k, v) in enumerate(rows, 1):
        put(ss, i, 1, k)
        put(ss, i, 2, v)
    ss.column_dimensions["A"].width = 50
    ss.column_dimensions["B"].width = 60

    wb.save(out)
    print(f"{out}: {len(messages)} messages, {arow - 2} attachments, {errors} unparsable, other files {dict(others)}")


if __name__ == "__main__":
    main()
