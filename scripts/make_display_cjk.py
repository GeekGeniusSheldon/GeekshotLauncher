"""Extend the Launcher display font with regional glyphs used in its CJK catalogs."""

import argparse
import hashlib
import json
import unicodedata
from pathlib import Path

from fontTools import subset
from fontTools.misc.roundTools import otRound
from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont


SOURCES = {
    "zh-Hans": ("SC", "Hans", "d68bafcb48a2707749396aa12bbbd833cb70401f3a9a689fd2902c7e0d295964"),
    "zh-Hant": ("TC", "Hant", "ac091cc8cd19e848202afc8fe6d3809b4526c8fdbdb4be82da20c4f785949591"),
    "ja": ("JP", "JP", "f4b373b226668ee33a6e54b02823dcd2d1209f17159f777421ae8c2275160369"),
    "ko": ("KR", "KR", "9e1d729e7e2b36f9ef439da102f8c134c10aabe46f1c843bf0aca5c043b86f76"),
}
SCRIPT_PREFIXES = ("CJK UNIFIED", "CJK COMPATIBILITY IDEOGRAPH", "HIRAGANA", "KATAKANA", "HANGUL", "BOPOMOFO")


def build(repo, path, locale, variant):
    fonts = repo / "assets" / "fonts"
    base = TTFont(fonts / "LongshotDisplay-Black.ttf", recalcTimestamp=False)
    donor = TTFont(path, recalcTimestamp=False)
    catalog = json.loads((repo / "assets" / "lang" / f"{locale}.json").read_text(encoding="utf-8"))
    characters = {char for value in catalog.values() if isinstance(value, str) for char in value}
    missing = {char for char in characters if ord(char) not in base.getBestCmap()}
    donor_map = donor.getBestCmap()
    unsupported = {
        char for char in missing if unicodedata.name(char, "").startswith(SCRIPT_PREFIXES)
        and ord(char) not in donor_map
    }
    if unsupported:
        raise ValueError(f"{locale}: source lacks {''.join(sorted(unsupported))}")
    codes = sorted(ord(char) for char in missing if ord(char) in donor_map
                   and unicodedata.east_asian_width(char) in ("W", "F", "H"))
    options = subset.Options()
    options.hinting = False
    options.layout_features = []
    select = subset.Subsetter(options=options)
    select.populate(unicodes=codes)
    select.subset(donor)
    donor = instantiateVariableFont(donor, {"wght": 900}, inplace=True)
    source_map = donor.getBestCmap()
    outlines = donor.getGlyphSet()
    scale = base["head"].unitsPerEm / donor["head"].unitsPerEm
    order = list(base.getGlyphOrder())

    for code in codes:
        if code > 0xFFFF:
            raise ValueError(f"{locale}: display cmap has no non-BMP catalog support for U+{code:X}")
        name = f"noto{code:04X}"
        source = source_map[code]
        outline = DecomposingRecordingPen(outlines)
        outlines[source].draw(outline)
        glyph = TTGlyphPen(None)
        outline.replay(TransformPen(glyph, (scale, 0, 0, scale, 0, 0)))
        base["glyf"][name] = glyph.glyph()
        advance, bearing = donor["hmtx"][source]
        base["hmtx"][name] = (otRound(advance * scale), otRound(bearing * scale))
        for table in base["cmap"].tables:
            if table.isUnicode():
                table.cmap[code] = name
        order.append(name)

    base.setGlyphOrder(order)
    base["OS/2"].recalcUnicodeRanges(base)
    family = f"Longshot Display {variant}"
    postscript = f"LongshotDisplay{variant}-Black"
    names = base["name"]
    replacements = {1: family, 3: postscript, 4: f"{family} Black", 6: postscript, 16: family, 21: family}
    copyright = donor["name"].getDebugName(0)
    if not copyright:
        raise ValueError(f"{locale}: missing upstream copyright")
    for record in names.names:
        if record.nameID in replacements:
            record.string = replacements[record.nameID]
        elif record.nameID == 0:
            record.string = f"{record.toUnicode()}\n{copyright}"

    target = fonts / f"{postscript}.ttf"
    base.save(target)
    print(f"{locale}: {len(codes)} additional glyphs, {target.stat().st_size:,} bytes")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sources", type=Path, help="folder with the pinned Noto CJK variable TTFs")
    parser.add_argument("--repo", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    for locale, (code, variant, sha256) in SOURCES.items():
        path = args.sources / f"NotoSans{code}-VF.ttf"
        if hashlib.sha256(path.read_bytes()).hexdigest() != sha256:
            raise ValueError(f"Unexpected source hash for {path.name}")
        build(args.repo, path, locale, variant)


if __name__ == "__main__":
    main()
