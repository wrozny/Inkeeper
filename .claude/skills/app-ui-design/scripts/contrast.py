"""Contrast of text or icons on a surface, with state overlays taken into account.

    python contrast.py 5f616c/ffffff 5f616c/ffffff+1b1c20@12

Each pair is foreground/surface. "+colour@percent" lays an overlay on the surface first, so
hovered and selected rows can be checked as they look on the screen. Exit code 1 if a pair is
below the minimum: 4.5 for text, or --min 3 for icons and large text.
"""

import argparse
import re
import sys


def rgb(text):
    digits = text.strip().lstrip("#")
    if len(digits) == 3:
        digits = "".join(d * 2 for d in digits)
    if not re.fullmatch(r"[0-9a-fA-F]{6}", digits):
        sys.exit(f"not a colour: {text!r} (expected rrggbb)")
    return [int(digits[i : i + 2], 16) for i in (0, 2, 4)]


def flatten(surface):
    base, *overlays = surface.split("+")
    colour = rgb(base)
    for overlay in overlays:
        top, _, percent = overlay.partition("@")
        try:
            share = float(percent) / 100
        except ValueError:
            sys.exit(f"overlay needs a percentage: {overlay!r} (expected rrggbb@12)")
        colour = [under + (over - under) * share for under, over in zip(colour, rgb(top))]
    return colour


def luminance(colour):
    linear = [c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4 for c in (v / 255 for v in colour)]
    return 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2]


def contrast(foreground, surface):
    light, dark = sorted((luminance(rgb(foreground)), luminance(flatten(surface))), reverse=True)
    return (light + 0.05) / (dark + 0.05)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("pairs", nargs="+", metavar="foreground/surface")
    parser.add_argument("--min", type=float, default=4.5, help="lowest accepted contrast (default 4.5)")
    options = parser.parse_args()

    failed = False
    for pair in options.pairs:
        foreground, slash, surface = pair.partition("/")
        if not slash:
            sys.exit(f"not a pair: {pair!r} (expected foreground/surface)")
        ratio = contrast(foreground, surface)
        failed |= ratio < options.min
        print(f"{'ok  ' if ratio >= options.min else 'FAIL'} {ratio:5.2f}  {pair}")
    sys.exit(failed)


if __name__ == "__main__":
    main()
