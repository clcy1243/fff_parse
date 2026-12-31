"""Recreate T84, T86 and T88 settings for eight independent scans. Emits JSON, never modifies FFFs.

For cropped jobs, given a native (w, h) raster, compute the top left as
((w - 512) * x_factor // 19, (h - 384) * y_factor // 21).
Merge each correction into a neutral scanner template. For each profile
replace just its Name, preserving the template's other ICC metadata.
"""
import argparse
import json
import random
import sys


def cases(seed=845317):
    rng = random.Random(seed)
    draw = rng.randint
    for index in range(8):
        for j in range(11):
            film = (index % 3, 0, 1, 2, 0, 1, 0, index % 3, 0, 0, 0)[j]
            correction = dict(
                FilmType=film, FilmCurve=4, Mode=5 if film == 2 else 1,
                EnhancedShadow=bool(film and draw(0, 1)),
                Contrast=draw(-22, 28), Brightness=draw(-15, 18),
                Gamma=rng.choice([1.2, 1.4, 1.6, 1.8, 1.9, 2., 2.2, 2.3, 2.5, 3.]),
                Shadow=[0] + [draw(0, 1200) for _ in range(3)],
                Highlight=[16383] + [draw(13200, 16383) for _ in range(3)],
                Gray=[128] + [draw(95, 160) for _ in range(3)],
                ApplyCC=bool(draw(0, 1)), Saturation=draw(-22, 22),
                ColorCorr=[draw(-14, 14) if rng.random() < .25 else 0 for _ in range(36)],
                ApplySliders=True, ApplyCurves=True, ApplyHistogram=True, Lightness=0,
                ApplyDust=False, ApplyCNFilter=False, ApplyUSM=False,
                Convert=False, EmbedProfile=True, EndPoints=[1, 1],
                DotColor=[0] * 7 + [255] * 7,
                Gradations=[dict(Points=[dict(X=0, Y=0, DY=1), dict(X=255, Y=255, DY=1)])
                            for _ in range(7)],
                InputProfile=dict(Name="Flextight X5 & 949"),
                RGBProfile=dict(Name="sRGB Color Space Profile.icm"),
                GrayProfile=dict(Name="Hasselblad Gray.icc"),
            )
            for ch in rng.sample(range(7), draw(1, 5)):
                count = draw(2, 5) if j == 4 else 1
                xs = sorted(rng.sample(range(30, 222), count))
                ys = sorted(max(2, min(252, x + draw(-45, 45))) for x in xs)
                correction["Gradations"][ch]["Points"][1:1] = [
                    dict(X=x, Y=y, DY=1) for x, y in zip(xs, ys)
                ]
            if j == 5:
                correction.update(Lightness=draw(5, 48))
            if j == 6:
                correction.update(ApplyUSM=True, USMAmount=rng.choice([50, 85, 100, 150, 200]),
                                  USMRadius=rng.choice([5, 10, 12, 20]), USMDarkLimit=draw(5, 25),
                                  USMNoiseLimit=rng.choice([0, 0, 5, 12]))
            if j == 7:
                correction.update(Convert=True, EmbedProfile=bool(index % 2))
            if j == 8:
                profile = rng.choice(["Hasselblad 250GCR 40K90.icc", "Hasselblad 280GCR 30K90.icc"])
                correction.update(Mode=4, Convert=bool(index % 2), CMYKProfile=dict(Name=profile))
            if j == 9:
                correction.update(ApplyDust=True, DustLevel=draw(15, 85))
            if j == 10:
                correction.update(ApplyCNFilter=True, ColorNoiseRadius=draw(3, 15),
                                  NoiseFilterBias=draw(5, 18),
                                  DotColor=[draw(0, 20) for _ in range(3)] + [0] * 4
                                  + [draw(225, 255) for _ in range(3)] + [255] * 4)
            crop = dict(x_factor=(j * 5 + 7) % 13 + 3, y_factor=j + 5) if j else None
            yield dict(id=f"T84-{index:02}{j:02}", scan=index, crop=crop, ImageCorrection=correction)



def mixed_cases(seed=861127):
    """Recreate T86 with two new crops per scan and two full-size jobs.

    For a cropped (w, h) source, the top left of the 512 x 384 crop is
    ((w - 512) * x_factor // 11, (h - 384) * y_factor // 18).
    """
    plan = list(cases(seed))
    for i in range(8):
        group = [job["ImageCorrection"] for job in plan[i*11:i*11+11]]
        for j in range(3 if i in (2, 5) else 2):
            correction = group[(4, 10, 0)[j]].copy()
            for field in ("ApplyUSM", "USMAmount", "USMRadius", "USMDarkLimit", "USMNoiseLimit"):
                correction[field] = group[6][field]
            film = (i + j + 1) % 3
            mode = 5 if film == 2 else (4 if j == 1 and i % 2 else 1)
            correction.update(ApplyDust=True, DustLevel=group[9]["DustLevel"],
                              Lightness=group[5]["Lightness"], FilmType=film, Mode=mode,
                              EnhancedShadow=bool(film and i % 2), Convert=True, ApplyCC=True)
            if mode == 4:
                correction["CMYKProfile"] = group[8]["CMYKProfile"]
            crop = None if j == 2 else dict(x_factor=(i * 3 + j * 4) % 9 + 1,
                                            y_factor=2 + j * 7 + i)
            yield dict(id=f"T86-{i:02}{j}", scan=i, crop=crop, ImageCorrection=correction)



def validation_cases(seed=881209):
    """Fresh regions for the frozen T87 build. Same crop divisors as T86."""
    for job in mixed_cases(seed):
        i = job["scan"]
        if int(job["id"][-1]) != (1, 1, 0, 0, 1, 1, 1, 1)[i]:
            continue
        job.update(id=f"T88-{i:02}", crop=dict(x_factor=(i * 5 + 2) % 10 + 1,
                                             y_factor=(i * 13 + 5) % 17 + 1))
        yield job


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    series = parser.add_mutually_exclusive_group()
    series.add_argument("--validation", action="store_true", help="T88 (default seed 881209)")
    series.add_argument("--mixed", action="store_true", help="T86 (default seed 861127)")
    parser.add_argument("--seed", type=int)
    args = parser.parse_args()
    generate = validation_cases if args.validation else mixed_cases if args.mixed else cases
    plan = generate() if args.seed is None else generate(args.seed)
    json.dump(list(plan), sys.stdout, indent=2)
    print()
