#!/usr/bin/env python3
"""Turns the pictures of Twemoji into the emoji font nyxr carries.

Usage: emoji_font.py twemoji/assets/svg assets/twemoji.ttf
The pictures come from https://github.com/jdecked/twemoji, tag v17.0.2 (CC-BY-4.0).
Needs the Python packages fonttools and picosvg. Each colour of a picture is a layer
(version 0 of COLR), which is the kind of emoji font that nyxr can draw at any size.
"""
import pathlib, sys
from multiprocessing import Pool

from fontTools.colorLib.builder import buildCOLR, buildCPAL
from fontTools.feaLib.builder import addOpenTypeFeaturesFromString
from fontTools.fontBuilder import FontBuilder
from fontTools.misc.transform import Transform
from fontTools.pens.cu2quPen import Cu2QuPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.svgLib.path import parse_path
from picosvg.svg import SVG

EM = 1024
# As large and as far apart as in Noto Color Emoji, so lines are as tall with either font.
WIDE, SIDE, TALL, LOW, UP, DOWN = 1276, 34, 1208, -252, 950, -250
# The library that draws the layers cuts off up to a pixel on the right and below. An
# invisible layer that is a little larger takes that.
ROOM = (0, -380, 1400, 956)
# Parts of longer emoji. They show nothing by themselves.
PARTS = [*map(ord, "#*0123456789"), 0x200D, 0x20E3, *range(0xE0020, 0xE0080)]

NAMED = {"black": "000000", "red": "ff0000", "green": "008000", "navy": "000080"}


def outline(d, move):
    pen = TTGlyphPen(None)
    parse_path(d, TransformPen(Cu2QuPen(pen, 0.5, reverse_direction=True), move))
    return pen.glyph()


def picture(path):
    """The layers of one picture, from the back to the front: a shape and its colour."""
    svg = SVG.parse(path)
    box = svg.view_box()
    svg = svg.topicosvg()
    k = TALL / 36
    # All are 36 by 36, but one that is less tall, which goes in the middle.
    move = Transform(k, 0, 0, -k, SIDE - box.x * k, LOW + TALL / 2 + (box.y + box.h / 2) * k)
    out = []
    for s in svg.shapes():
        fill = s.fill.lstrip("#")
        fill = NAMED.get(fill, fill)
        if len(fill) == 3:
            fill = "".join(c * 2 for c in fill)
        rgb = bytes.fromhex(fill)
        assert len(rgb) == 3, (path, s.fill)
        g = outline(s.as_path().d, move)
        if g.numberOfContours:
            out.append((g, (*(c / 255 for c in rgb), round(s.opacity * s.fill_opacity, 3))))
    assert out, path
    return out


def main():
    files = {}
    for f in sorted(pathlib.Path(sys.argv[1]).glob("*.svg")):
        # What marks an emoji as coloured is skipped when a font is asked for a picture.
        codes = tuple(c for c in (int(x, 16) for x in f.stem.split("-")) if c != 0xFE0F)
        if codes != (0xE50A,):  # The sign of a company, not an emoji.
            files[codes] = str(f)
    if not files:
        sys.exit("No Twemoji pictures in " + sys.argv[1])
    with Pool() as pool:
        pictures = dict(zip(files, pool.map(picture, files.values(), 32)))

    name = lambda codes: "u" + "_".join(f"{c:x}" for c in codes)
    empty = TTGlyphPen(None).glyph()
    glyphs, cmap, layers, shapes = {".notdef": empty, "space": empty}, {0x20: "space"}, {}, {}
    wide = {".notdef": WIDE, "space": WIDE // 4}
    singles = {c for codes in pictures for c in codes}
    for c in sorted(singles | set(PARTS)):
        cmap[c] = name((c,))
        glyphs[cmap[c]], wide[cmap[c]] = empty, 0
    for codes in pictures:
        glyphs[name(codes)], wide[name(codes)] = empty, WIDE
    clear = (0.0, 0.0, 0.0, 0.0)
    pen = TTGlyphPen(None)
    x0, y0, x1, y1 = ROOM
    pen.moveTo((x0, y0)), pen.lineTo((x0, y1)), pen.lineTo((x1, y1)), pen.lineTo((x1, y0)), pen.closePath()
    glyphs["room"] = pen.glyph()
    colours = {clear: 0}
    for codes, parts in pictures.items():
        own = layers[name(codes)] = [("room", 0)]
        for g, colour in parts:
            key = (bytes(g.coordinates.array.tobytes()), bytes(g.flags), tuple(g.endPtsOfContours))
            if key not in shapes:
                shapes[key] = f"s{len(shapes)}"
                glyphs[shapes[key]] = g
            own.append((shapes[key], colours.setdefault(colour, len(colours))))
    count = sum(map(len, layers.values()))
    assert count < 65536 and len(glyphs) < 65536, (count, len(glyphs))

    fb = FontBuilder(EM, isTTF=True)
    fb.setupGlyphOrder(list(glyphs))
    fb.setupCharacterMap(cmap)
    fb.setupGlyf(glyphs)
    left = fb.font["glyf"]
    fb.setupHorizontalMetrics({g: (wide.get(g, WIDE), getattr(left[g], "xMin", 0)) for g in glyphs})
    fb.setupHorizontalHeader(ascent=UP, descent=DOWN)
    fb.setupOS2(sTypoAscender=UP, sTypoDescender=DOWN, usWinAscent=UP, usWinDescent=-DOWN)
    licence = pathlib.Path(__file__).resolve().parents[1] / "assets" / "twemoji.LICENSE"
    notices = [s for s in licence.read_text(encoding="utf-8").splitlines() if s.startswith("Copyright ")]
    if not notices:
        sys.exit("No copyright notice in " + str(licence))
    fb.setupNameTable({
        "familyName": "nyxr Twemoji", "styleName": "Regular", "psName": "nyxr-Twemoji", "version": "Version 17.0.2",
        "copyright": ". ".join(notices) + ". Turned into a font for nyxr.",
        "licenseDescription": "Creative Commons Attribution 4.0 International (CC-BY-4.0)",
        "licenseInfoURL": "https://creativecommons.org/licenses/by/4.0/",
        "vendorURL": "https://github.com/jdecked/twemoji",
    }, mac=False)
    fb.setupPost(keepGlyphNames=False)
    fb.font["COLR"] = buildCOLR(layers, version=0)
    fb.font["CPAL"] = buildCPAL([list(colours)])
    longer = sorted((c for c in pictures if len(c) > 1), key=len, reverse=True)
    rules = "".join(f"sub {' '.join(name((c,)) for c in codes)} by {name(codes)};\n" for codes in longer)
    addOpenTypeFeaturesFromString(fb.font, "languagesystem DFLT dflt;\nfeature ccmp {\n" + rules + "} ccmp;")
    # The same pictures always give the same file.
    fb.font["head"].created = fb.font["head"].modified = 0
    fb.font.recalcTimestamp = False
    fb.save(sys.argv[2])
    print(f"{len(pictures)} emoji, {len(shapes)} shapes, {count} layers, {len(colours)} colours")


if __name__ == "__main__":
    main()
