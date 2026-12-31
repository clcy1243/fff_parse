"""Compare local RGB16 and Gray16 exports with the T76–T79 Rust example."""
import argparse
import ctypes as ct
from contextlib import ExitStack
import json
from pathlib import Path
import subprocess
import sys

import numpy as np
import tifffile


def profile_bytes(path, channels):
    if path.suffix.lower() in (".tif", ".tiff"):
        with tifffile.TiffFile(path) as tif:
            tag = tif.pages[0].tags.get(34675)
            if tag is None:
                raise ValueError("profile carrier has no ICC tag")
            blob = tag.value
    else:
        blob = path.read_bytes()
    space = b"RGB " if channels == 3 else b"GRAY"
    if (len(blob) < 128 or blob[36:40] != b"acsp" or blob[16:20] != space
            or int.from_bytes(blob[:4], "big") != len(blob)):
        raise ValueError("invalid ICC length, signature or color space")
    return blob


def convert(samples, source, target):
    """Run the observed Windows ICM transform on rows of native samples."""
    if sys.platform != "win32":
        raise RuntimeError("Convert requires Windows ICM")
    handle, word = ct.c_void_p, ct.c_uint32

    class Profile(ct.Structure):
        _fields_ = [("kind", word), ("data", handle), ("size", word)]

    # The SDK COLOR union includes a DWORD and a pointer for alignment.
    class Alignment(ct.Structure):
        _fields_ = [("reserved1", word), ("reserved2", handle)]

    cms = ct.WinDLL("mscms.dll", use_last_error=True)

    def bind(name, result, *args):
        func = getattr(cms, name)
        func.argtypes, func.restype = args, result

        def checked(*values):
            ret = func(*values)
            if not ret:
                raise ct.WinError(ct.get_last_error())
            return ret
        return checked

    open_profile = bind("OpenColorProfileW", handle, ct.POINTER(Profile), word, word, word)
    close_profile = bind("CloseColorProfile", word, handle)
    create = bind("CreateMultiProfileTransform", handle, ct.POINTER(handle), word,
                  ct.POINTER(word), word, word, word)
    delete = bind("DeleteColorTransform", word, handle)
    translate = bind("TranslateColors", word, handle, handle, word, word, handle, word)
    _, width, channels = samples.shape
    kind = 2 if channels == 3 else 1  # COLOR_RGB or COLOR_GRAY
    buffers = [ct.create_string_buffer(profile_bytes(path, channels))
               for path in (source, target)]
    with ExitStack() as stack:
        profiles = []
        for buffer in buffers:
            # PROFILE_MEMBUFFER, PROFILE_READ, FILE_SHARE_READ, OPEN_EXISTING
            info = Profile(2, ct.addressof(buffer), len(buffer) - 1)
            profile = open_profile(ct.byref(info), 1, 1, 3)
            stack.callback(close_profile, profile)
            profiles.append(profile)
        transform = create((handle * 2)(*profiles), 2, ct.byref(word(0)), 1, 3, 0)
        stack.callback(delete, transform)
        stride = ct.sizeof(Alignment) // ct.sizeof(ct.c_uint16)
        src = np.zeros((width, stride), dtype=np.uint16)
        dst = np.zeros_like(src)
        output = np.empty_like(samples)
        for i, row in enumerate(samples):
            src[:, :channels] = row
            translate(transform, src.ctypes.data, width, kind, dst.ctypes.data, kind)
            output[i] = dst[:, :channels] & 0xfffc
        return output


def check(probe, root, case):
    paths = {key: root / case[key] for key in ("input", "reference")}
    for key in ("source_icc", "target_icc"):
        if key in case:
            paths[key] = root / case[key]
    for key, path in paths.items():
        if not path.is_file():
            raise FileNotFoundError(key)

    proc = subprocess.run([probe, paths["input"]], stdout=subprocess.PIPE, check=True)
    header, sep, pixels = proc.stdout.partition(b"\n")
    del proc
    if not sep:
        raise ValueError("missing probe header")
    width, height, channels, needs_icm = map(int, header.split())
    if width <= 0 or height <= 0 or channels not in (1, 3) or needs_icm not in (0, 1):
        raise ValueError("invalid probe geometry or conversion flag")
    shape = (height, width, channels)
    actual = np.frombuffer(pixels, dtype="<u2").reshape(shape)
    if needs_icm:
        actual = convert(actual, paths["source_icc"], paths["target_icc"])
    elif "source_icc" in case or "target_icc" in case:
        raise ValueError("profiles supplied for a Convert-off input")

    with tifffile.TiffFile(paths["reference"]) as tif:
        page = tif.pages[0]
        if page.photometric != (2 if channels == 3 else 1):
            raise ValueError("expected RGB or black-is-zero gray")
        ref = page.asarray()
    if channels == 1 and ref.ndim == 2:
        ref = ref[:, :, None]
    if ref.shape != shape or ref.dtype != np.uint16:
        raise ValueError("reference dimensions or bit depth differ")

    stats = []
    for c in range(channels):
        delta = np.abs(actual[:, :, c].astype(np.int32) - ref[:, :, c])
        stats.append((int(np.count_nonzero(delta)), int(delta.max()), float(delta.mean())))
    return actual.size, stats


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("--probe", required=True, type=Path)
    args = parser.parse_args()
    if not args.probe.is_file():
        parser.error("probe executable not found")
    try:
        cases = json.loads(args.manifest.read_text(encoding="utf-8-sig"))
        if not isinstance(cases, list) or not cases:
            parser.error("expected a nonempty array of cases")
        ids = [c["id"] for c in cases]
        if not all(isinstance(v, str) and v.strip() for v in ids) or len(set(ids)) != len(ids):
            parser.error("case IDs must be unique nonempty strings")
    except (OSError, ValueError, KeyError, TypeError) as exc:
        parser.error(str(exc))

    passed = failed = missing = errors = total = 0
    for case in cases:
        label = case["id"]
        try:
            count, stats = check(args.probe.resolve(), args.manifest.parent, case)
        except FileNotFoundError as exc:
            print(label, "missing", exc, file=sys.stderr)
            missing += 1
            continue
        except (OSError, ValueError, KeyError, TypeError, RuntimeError,
                subprocess.CalledProcessError) as exc:
            print(label, "error", exc, file=sys.stderr)
            errors += 1
            continue
        total += count
        if any(changed for changed, _, _ in stats):
            failed += 1
        else:
            passed += 1
        print(label, "changed/max/MAE", stats, flush=True)
    print(f"planned={len(cases)} measured={passed+failed} passed={passed} "
          f"failed={failed} missing={missing} errors={errors} values={total}")
    return 2 if missing or errors else int(failed != 0)


if __name__ == "__main__":
    sys.exit(main())
