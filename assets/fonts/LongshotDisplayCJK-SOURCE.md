# Regional Longshot Display faces

The regular Longshot Display Black face supplies the Encode Sans glyphs, spacing and vertical metrics in each regional face. The added outlines come from the corresponding regional Noto Sans CJK 2.004 Black instance. Each face includes the missing East Asian letters and punctuation represented in the current app catalog for that locale. Names and other user text can contain characters outside those subsets and still use Slint's existing fallback path. The body continues to use Atkinson Hyperlegible Next.

The [upstream regional TTFs](https://github.com/notofonts/noto-cjk/tree/Sans2.004/Sans/Variable/TTF/Subset) are pinned by SHA-256 in [`scripts/make_display_cjk.py`](../../scripts/make_display_cjk.py). The generator takes only outlines missing from the base, rescales them to the Encode Sans units per em, and preserves the base glyph IDs and shaping tables. It gives the derived faces new internal names and preserves the Encode Sans and Adobe copyright notices. See [Encode Sans license](LongshotDisplay-OFL.txt) and [Noto CJK license](Noto-CJK-OFL.txt).

To refresh the checked-in binaries after a CJK catalog adds characters, run `python scripts/make_display_cjk.py <directory-with-pinned-source-ttfs>` using FontTools 4.61.1. Packaging uses these checked-in faces and does not download fonts.
