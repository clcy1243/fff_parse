"""Compare embedded-history viewer exports with independent FlexColor TIFFs.

Local manifest: a JSON array of {id, input, reference}. Paths are relative
to the manifest. Use anonymous IDs. The report contains no file paths.
"""
import argparse
import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np
import tifffile


def compare(reference, actual, resolution=False):
    with tifffile.TiffFile(reference) as src, tifffile.TiffFile(actual) as dst:
        a, b = src.pages[0], dst.pages[0]
        for field in ("shape", "dtype", "bitspersample", "photometric", "samplesperpixel"):
            if getattr(a, field) != getattr(b, field):
                return {"status": "incompatible", "field": field}
        if resolution:
            for tag in (282, 283, 296):
                if tag not in a.tags or tag not in b.tags or a.tags[tag].value != b.tags[tag].value:
                    return {"status": "incompatible", "field": str(tag)}
        if a.dtype not in (np.bool_, np.uint8, np.uint16):
            return {"status": "unsupported"}
        if a.axes not in ("YX", "YXS") or b.axes != a.axes:
            return {"status": "unsupported layout"}
        # tifffile uses a temporary mapping when a page cannot be mapped directly.
        x, y = a.asarray(out="memmap"), b.asarray(out="memmap")
        n = a.samplesperpixel
        counts = np.zeros(n, dtype=np.int64)
        maximum = pixels = 0
        for start in range(0, a.imagelength, 128):
            rows = slice(start, start + 128)
            delta = np.abs(x[rows].astype(np.int32) - y[rows]).reshape(-1, n)
            counts += np.count_nonzero(delta, axis=0)
            pixels += int(np.count_nonzero(delta.any(axis=1)))
            maximum = max(maximum, int(delta.max()))
        del x, y
        return dict(status="different" if pixels else "exact",
                    pixels=a.imagewidth * a.imagelength, different_pixels=pixels,
                    different_samples=counts.tolist(), max_abs=maximum)


def render(viewer, base, case, resolution=False):
    src, ref = (base / case[field] for field in ("input", "reference"))
    if not src.is_file() or not ref.is_file():
        return {"status": "missing"}
    with tempfile.TemporaryDirectory(prefix="fff-viewer-") as tmp:
        out = Path(tmp) / "render.tif"
        proc = subprocess.run([viewer, "--flex-export", src, out],
                              capture_output=True, timeout=600, check=False)
        if proc.returncode or not out.is_file():
            return {"status": "export failed", "code": proc.returncode}
        return compare(ref, out, resolution)


def ordered(viewer, base, jobs, resolution):
    """Preserve the curve history of one reference batch, including its order."""
    with tempfile.TemporaryDirectory(prefix="fff-batch-") as tmp:
        command = [viewer, "--flex-export-batch"]
        pairs = []
        for i, job in enumerate(jobs):
            src, ref = (base / job[key] for key in ("input", "reference"))
            if not src.is_file() or not ref.is_file():
                raise FileNotFoundError()
            dst = Path(tmp) / f"{i}.tif"
            command.extend([src, dst])
            pairs.append((ref, dst))
        subprocess.run(command, capture_output=True, timeout=600 * len(jobs), check=True)
        return [compare(ref, out, resolution) for ref, out in pairs]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("--viewer", type=Path, required=True)
    parser.add_argument("--report", type=Path, help="New JSON file (never overwritten)")
    parser.add_argument("--ordered", action="store_true",
                        help="Use one FlexColor batch in manifest order")
    parser.add_argument("--resolution", action="store_true",
                        help="Require exact X/Y resolution and unit tags")
    args = parser.parse_args()
    if not args.viewer.is_file() or not args.manifest.is_file():
        parser.error("viewer or manifest missing")
    if args.report and args.report.exists():
        parser.error("report already exists")
    viewer = args.viewer.resolve()
    try:
        jobs = json.loads(args.manifest.read_text(encoding="utf-8-sig"))
        if not jobs or not isinstance(jobs, list):
            raise ValueError()
        ids = [job["id"] for job in jobs]
        if len(set(ids)) != len(jobs) or not all(re.fullmatch(r"[A-Za-z0-9_.-]+", k) for k in ids):
            raise ValueError()
    except (OSError, ValueError, TypeError, KeyError):
        parser.error("expected a nonempty array with unique anonymous string IDs")
    results = {}
    batch = None
    if args.ordered:
        try:
            batch = ordered(viewer, args.manifest.parent, jobs, args.resolution)
        except Exception as exc:
            parser.error(f"ordered batch failed ({type(exc).__name__})")
    for i, (key, job) in enumerate(zip(ids, jobs)):
        try:
            result = (batch[i] if batch is not None else
                      render(viewer, args.manifest.parent, job, args.resolution))
        except Exception as exc:
            result = {"status": "error", "error": type(exc).__name__}
        results[key] = result
        print(key, json.dumps(result, separators=(",", ":")), flush=True)
    if args.report:
        with args.report.open("x", encoding="utf-8") as report:
            json.dump(results, report, indent=2)
    exact = sum(v["status"] == "exact" for v in results.values())
    total = sum(v.get("pixels", 0) for v in results.values())
    diff = sum(v.get("different_pixels", 0) for v in results.values())
    print(f"planned {len(jobs)}, exact {exact}, compared pixels {total}, differing pixels {diff}")
    if any(v["status"] not in ("exact", "different") for v in results.values()):
        return 2
    return int(exact != len(jobs))


if __name__ == "__main__":
    sys.exit(main())
