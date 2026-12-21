# /// script
# dependencies = ["fonttools==4.69.1"]
# ///
"""Run with uv to rebuild the single-glyph DirectWrite menu face from the Venix mark."""

from pathlib import Path
from xml.etree import ElementTree

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.cu2quPen import Cu2QuPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.svgLib.path import parse_path

root = Path(__file__).resolve().parents[1]
path = ElementTree.parse(root / "venix/assets/menu.svg").find("{*}path")
pen = TTGlyphPen(None)
parse_path(path.attrib["d"], TransformPen(Cu2QuPen(pen, 1), (52, 0, 0, -52, 0, 990)))

font = FontBuilder(1000, isTTF=True)
font.setupGlyphOrder([".notdef", "venix"])
font.setupCharacterMap({ord("𝙑"): "venix"})
font.setupGlyf({".notdef": TTGlyphPen(None).glyph(), "venix": pen.glyph()})
font.setupHorizontalMetrics({".notdef": (500, 0), "venix": (1248, 52)})
font.setupHorizontalHeader(ascent=950, descent=-200)
font.setupNameTable({
    "familyName": "Venix Menu", "styleName": "Regular",
    "fullName": "Venix Menu Regular", "psName": "VenixMenu-Regular",
    "uniqueFontIdentifier": "Venix Menu 1.0", "version": "Version 1.0",
})
font.setupOS2(sTypoAscender=950, sTypoDescender=-200, usWinAscent=950, usWinDescent=200)
font.setupPost()
font.setupMaxp()
font.font["head"].created = font.font["head"].modified = 3_800_000_000
font.font.recalcTimestamp = False
font.save(root / "crates/runtime-desktop/src/venix-menu.ttf")
