"""Audit paired FlexColor TIFFs and one captured row per export (T83)."""
import argparse
import csv
import hashlib
import json
import re
import sys
from pathlib import Path

import numpy as np
import tifffile

STAGES = "src in lut c1 c2 flip out post".split()
TAGS = (254, 258, 259, 262, 274, 277, 282, 283, 296, 317, 320, 338, 339)


def read_image(path):
    with tifffile.TiffFile(path) as tif:
        page = tif.pages[0]
        pixels = page.asarray()
        if pixels.dtype not in (np.bool_, np.uint8, np.uint16):
            raise ValueError("unexpected sample format")
        tags = {k: page.tags[k].value for k in TAGS if k in page.tags}
        icc = page.tags[34675].value if 34675 in page.tags else None
        return pixels, tags, icc


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").digest()


def same_format(a, b):
    return a.shape == b.shape and a.dtype == b.dtype


def counts(a, b):
    return "/".join(str(int(n)) for n in np.count_nonzero(a != b, axis=0))


def load_trace(root, case):
    def words(tag, length=None):
        path = root / case["trace"] / f"{case['id']}-{tag}.bin"
        byte_count = path.stat().st_size
        if byte_count == 0 or byte_count % 2 or (length and byte_count != 2 * length):
            raise ValueError(f"invalid size for {tag}")
        return np.fromfile(path, dtype="<u2")

    tables = np.stack([words(c, 16384) for c in "RGB"], axis=1)
    row = words("src").reshape(-1, 3)
    if row.shape[0] != case["width"]:
        raise ValueError("capture width differs from manifest")
    rows = [row] + [words(tag, row.size).reshape(-1, 3) for tag in STAGES[1:]]
    if tables.max() >= 16384 or rows[1].max() >= 16384:
        raise ValueError("out-of-range LUT value or index")
    return tables, rows


def measure(root, case, ref):
    base, repeat = (root / case[k] for k in ("base", "repeat"))
    if base.samefile(repeat):
        raise ValueError("expected independent exports")
    img, tags, icc = read_image(base)
    other, meta, profile = read_image(repeat)
    control, ref_tags, ref_icc = read_image(root / ref["base"])
    tables, rows = load_trace(root, case)
    ref_tables, _ = load_trace(root, ref)
    predicted = tables[rows[1], np.arange(3)]
    lut_errors = int(np.count_nonzero(predicted != rows[2]))
    pixels_match = same_format(img, other) and np.array_equal(img, other)
    comparable = same_format(img, control)
    changed = maximum = "-"
    effect = "format"
    if comparable:
        channels = img.shape[2] if img.ndim == 3 else 1
        a, b = (v.reshape(-1, channels) for v in (img, control))
        changed = counts(a, b)
        delta = np.abs(a.astype(np.int32) - b.astype(np.int32))
        maximum = "/".join(map(str, delta.max(axis=0)))
        effect = "pixel" if delta.any() else "same"
    if ref["id"] == case["id"]:
        effect = "control"
    keys = sorted(set(tags) | set(ref_tags))
    out = dict(
        id=case["id"], ref=ref["id"], change=case["change"], effect=effect,
        shape="x".join(map(str, img.shape)), dtype=img.dtype.name,
        changed=changed, max_abs=maximum, icc_changed=int(icc != ref_icc),
        tags_changed="/".join(str(k) for k in keys if tags.get(k) != ref_tags.get(k)),
        table_changes=counts(tables, ref_tables), row=case["row"], width=case["width"],
        lut_errors=lut_errors, repeat_pixels=int(pixels_match), repeat_tags=int(tags == meta),
        repeat_icc=int(icc == profile), repeat_file=int(digest(base) == digest(repeat)),
    )
    for name, a, b in zip(STAGES[1:], rows, rows[1:]):
        out["to_" + name] = int(np.count_nonzero(a != b))
    return out, img.size


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("manifest", type=Path)
    ap.add_argument("--strict", action="store_true", help="require identical files")
    args = ap.parse_args()
    try:
        cases = json.loads(args.manifest.read_text(encoding="utf-8-sig"))
        if not isinstance(cases, list) or not cases:
            raise ValueError("expected a nonempty list")
        by_id = {item["id"]: item for item in cases}
        if len(by_id) != len(cases) or not all(re.fullmatch(r"[A-Za-z0-9_-]+", k) for k in by_id):
            raise ValueError("invalid or duplicate IDs")
        writer = None
        failed = total = file_diffs = errors = 0
        for item in cases:
            try:
                line, n = measure(args.manifest.parent, item, by_id[item["ref"]])
            except (OSError, IndexError, ValueError, TypeError, KeyError) as exc:
                errors += 1
                print(item["id"], exc, file=sys.stderr)
                continue
            if writer is None:
                writer = csv.DictWriter(sys.stdout, fieldnames=line, lineterminator="\n")
                writer.writeheader()
            writer.writerow(line)
            total += n
            file_diffs += 1 - line["repeat_file"]
            failed += int(bool(line["lut_errors"]) or not line["repeat_pixels"]
                          or not line["repeat_tags"] or (args.strict and not line["repeat_file"]))
        print(f"planned={len(cases)} measured={len(cases)-errors} failed={failed} "
              f"errors={errors} file_diffs={file_diffs} values={total}", file=sys.stderr)
        return 2 if errors else int(failed > 0)
    except (ValueError, KeyError, TypeError, OSError) as exc:
        ap.error(str(exc))


if __name__ == "__main__":
    sys.exit(main())
