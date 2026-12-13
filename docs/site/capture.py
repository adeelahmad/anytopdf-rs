#!/usr/bin/env python3
"""Capture the screenshots for the scroll walkthrough from a real anytopdf run.

    cargo build --release -p anytopdf
    python3 docs/site/capture.py [--bin target/release/anytopdf]

Needs Pillow, Tesseract and Poppler (pdftoppm, pdftotext), like docs/demo/record.py,
whose receipt photo and terminal renderer it reuses. It converts a small inbox
(phone photo of a receipt, WhatsApp export, an email, a note) and writes into
docs/site/shots/:

- page-*.jpg: the pages of the produced PDF (chat, email, receipt, note,
  provenance), used for the "assemble" story
- terminal-*.png: the real output of convert, search, ask, extract and doctor
- layer.png: the receipt page with the words of its invisible text layer outlined
- boxes.jpg: the receipt page rendered with --draw-boxes=ocr
- before-after.png: the phone photo next to the flattened page

Nothing is mocked: every pixel of text comes from the binary's own output.
"""

import argparse
import importlib.util
import json
import re
import shlex
import shutil
import tempfile
import textwrap
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
SHOTS = HERE / "shots"

spec = importlib.util.spec_from_file_location("record", ROOT / "docs" / "demo" / "record.py")
record = importlib.util.module_from_spec(spec)
spec.loader.exec_module(record)

EMAIL = """\
From: Northwind Hardware <orders@northwind.example>
To: me@example.com
Subject: Your Northwind order 4471 has shipped
Date: Fri, 18 Sep 2026 16:05:00 +0100
MIME-Version: 1.0
Content-Type: text/plain; charset=utf-8

Hi,

Your order 4471 (brass hinges, oak board, router bit) left our Portsmouth
warehouse today. Total charged to VISA ending 4821: GBP 128.40.

Tracking: NW-77310-PX. Expected delivery Monday 21 September.

Northwind Hardware
"""

NOTE = """\
# Shed repair

- Hinges and oak board bought at Northwind (receipt in inbox)
- Sam pays half: GBP 64.20
- Fix the door on Saturday at 10am
"""


def terminal_png(cmd, out, path, highlight=None, width=92, max_lines=20):
    """One terminal frame holding a command and its real output."""
    term = record.Terminal()
    term.lines.append(("cmd", cmd))
    lines = out.splitlines()
    wrapped = []
    for line in lines:
        wrapped.extend(textwrap.wrap(line, width) or [""])
    if len(wrapped) > max_lines:
        wrapped = wrapped[: max_lines - 1] + ["…"]
    for chunk in wrapped:
        kind = "hit" if highlight and highlight.lower() in chunk.lower() else "out"
        term.lines.append((kind, chunk))
    term.W = 1000
    term.H = 46 + len(term.lines) * term.LINE + 24
    term.frame(0)
    term.frames[-1][0].save(path, optimize=True)


def layer_png(pdf, cwd, path):
    """The receipt page's hidden text layer on its own: each word's box and text."""
    record.run(f"pdftoppm -f 1 -l 1 -r 90 -png {shlex.quote(str(pdf))} layer", cwd)
    page_png = next(Path(cwd).glob("layer*.png"))
    page = Image.open(page_png).convert("RGB")
    html = record.run(f"pdftotext -f 1 -l 1 -bbox {shlex.quote(str(pdf))} -", cwd)
    size = re.search(r'<page width="([\d.]+)" height="([\d.]+)"', html)
    sx, sy = page.width / float(size.group(1)), page.height / float(size.group(2))
    words = re.findall(
        r'<word xMin="([\d.]+)" yMin="([\d.]+)" xMax="([\d.]+)" yMax="([\d.]+)">([^<]*)</word>', html)
    if not words:
        raise SystemExit("the receipt page has no text layer; OCR did not run")
    overlay = Image.new("RGBA", page.size, (11, 16, 32, 70))
    d = ImageDraw.Draw(overlay)
    for x0, y0, x1, y1, text in words:
        box = [float(x0) * sx - 2, float(y0) * sy - 2, float(x1) * sx + 2, float(y1) * sy + 2]
        hit = "total" in text.lower() or "128.40" in text
        d.rectangle(box, fill=(255, 210, 77, 170) if hit else (255, 122, 61, 60),
                    outline=(255, 122, 61, 255), width=2)
        size = max(8, int((box[3] - box[1]) * 0.7))
        font = ImageFont.truetype(str(record.MONO_BOLD), size)
        d.text((box[0] + 2, box[1] + 1), text, font=font, fill=(255, 255, 255, 235))
    overlay.save(path, optimize=True)
    return len(words)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--bin", default=str(ROOT / "target" / "release" / "anytopdf"))
    args = parser.parse_args()
    binary = Path(args.bin).resolve()
    for tool in ("tesseract", "pdftoppm", "pdftotext"):
        if not shutil.which(tool):
            raise SystemExit(f"{tool} is required to capture the walkthrough")

    SHOTS.mkdir(exist_ok=True)
    for old in SHOTS.iterdir():
        old.unlink()
    work = Path(tempfile.gettempdir()) / "anytopdf-demo"
    shutil.rmtree(work, ignore_errors=True)
    inbox = work / "inbox"
    inbox.mkdir(parents=True)
    try:
        record.make_photo(inbox / "receipt.jpg")
        (inbox / "WhatsApp Chat with Sam.txt").write_text(record.CHAT, encoding="utf-8")
        (inbox / "order-shipped.eml").write_text(EMAIL, encoding="utf-8")
        (inbox / "shed.md").write_text(NOTE, encoding="utf-8")
        bindir = work / "bin"
        bindir.mkdir()
        (bindir / "anytopdf").symlink_to(binary)
        env = (f"PATH={shlex.quote(str(bindir))}:$PATH SOURCE_DATE_EPOCH=1790000000 "
               f"ANYTOPDF_INDEX={shlex.quote(str(work / 'index.sqlite'))}")

        def sh(cmd):
            return record.run(f"{env} sh -c {shlex.quote(cmd)}", work)

        steps = [
            ("terminal-convert.png", "anytopdf inbox --index -o inbox.pdf", None),
            ("terminal-text.png", "pdftotext inbox.pdf - | grep -i total", "total"),
            ("terminal-extract.png",
             "anytopdf extract inbox.pdf --json | jq -c '.manifest.sources[] | {name, sha256: .sha256[:16], pages: .pages.first}'",
             None),
            ("terminal-search.png", "anytopdf search northwind", "northwind"),
            ("terminal-ask.png", 'anytopdf ask inbox.pdf "How much was the Northwind receipt?" --top 2 | head -14',
             "128.40"),
            ("terminal-doctor.png", "anytopdf doctor", None),
        ]
        for name, cmd, highlight in steps:
            if "jq" in cmd and not shutil.which("jq"):
                cmd = cmd.replace(" | jq -c '.manifest.sources[] | {name, sha256: .sha256[:16], pages: .pages.first}'", " | head -c 1500")
            terminal_png(cmd, sh(cmd), SHOTS / name, highlight=highlight)

        record.run(f"pdftoppm -r 60 -jpeg -jpegopt quality=82 {shlex.quote(str(work / 'inbox.pdf'))} page", work)
        pages = sorted(work.glob("page-*.jpg"))
        kinds = {"WhatsApp chat": "chat", "Subject:": "email", "Shed repair": "note", "Provenance": "provenance"}
        for i, page in enumerate(pages, 1):
            text = record.run(f"pdftotext -f {i} -l {i} inbox.pdf -", work)
            name = next((v for k, v in kinds.items() if k in text), "receipt")
            shutil.copy(page, SHOTS / f"page-{name}.jpg")

        sh("cd inbox && anytopdf receipt.jpg -o receipt.pdf")
        sh("cd inbox && anytopdf receipt.jpg --draw-boxes=ocr -o boxes.pdf")
        words = layer_png(inbox / "receipt.pdf", inbox, SHOTS / "layer.png")
        record.run(f"pdftoppm -f 1 -l 1 -r 90 -jpeg -jpegopt quality=85 boxes.pdf boxes", inbox)
        shutil.copy(next(inbox.glob("boxes*.jpg")), SHOTS / "boxes.jpg")
        record.before_after(inbox / "receipt.jpg", inbox / "receipt.pdf", inbox, SHOTS / "before-after.png")
        photo = Image.open(inbox / "receipt.jpg")
        photo.thumbnail((600, 720))
        photo.save(SHOTS / "receipt.jpg", quality=82)

        (SHOTS / "shots.json").write_text(json.dumps(
            {"pages": len(pages), "receipt_words": words}, indent=2) + "\n", encoding="utf-8")
    finally:
        shutil.rmtree(work, ignore_errors=True)
    print(f"wrote {len(list(SHOTS.iterdir()))} files to {SHOTS.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
