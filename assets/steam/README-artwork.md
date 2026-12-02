# Steam capsule artwork: where it comes from

Four slot files, in the four slots Steam's library reads (the launcher writes them under both the
32-bit and the 64-bit grid key, never over a capsule the user chose), plus their **originals**:
`src_<slot>.png` are the shipped pre-wordmark art, kept as committed siblings because
`scripts/make_artwork.py` reads only those and writes only the slot files. Feeding the composed
capsules back in would cut the glyph out of a picture of itself, so the script refuses.

- `capsule_920x430.png` — the landscape tile (Steam deck/library); RGB like all capsules: Steam
  scales with premultiplied alpha, and a capsule with an alpha channel renders its dark edges wrong
- `capsulep_600x900.png` — the portrait tile (Gaming Mode on the Deck)
- `hero_1920x620.png` — the hero strip
- `logo_998x323.png` — the logo slot (the one slot that keeps real transparency)

**Two older revisions are carried on purpose**, in `previous/` and `older/`: the hero and logo the launcher shipped
before this change (byte-identical to the copies `main` carries, the release in the field) and the hero and logo the
Rust port shipped (`5932797e`). `artwork()` compares a grid slot's bytes against all three of its own revisions
before it removes anything, so a tile written by an installed release gives up its hero and logo to a build's own
banner instead of holding them forever. A file matching none of them belongs to the player or to Steam and is never
touched. When the artwork changes again, move what was in `previous/` down to `older/` and copy the release in the
field's hero and logo into `previous/`; the three tests in `game::steam::hero_art` name each pair.

**The mark comes from one master.** `scripts/make_artwork.py` draws the glyph from
`assets/longshot.png` (the same file the game build composes its banner from) and sets `LONGSHOT` under it
at 15% of the glyph's height, the banner's own ratio. The `src_` files contribute only their size and
their flat field: their baked glyph is never cut out or reused. A branding change is therefore one
master file, then a regeneration.

**Do not hand-edit the slot files.** Run `python3 scripts/make_artwork.py assets/steam`,
look at the output, commit. The recipe mirrors the emulator's own start-up screen (Longshot
`gpu/vk/vk_menu.cpp` `draw_startup`, `gpu/vk/vk_ui.h`): the Longshot glyph, `LONGSHOT` under it
in Libertinus Serif Semibold (the fallback face the start-up screen itself uses; the game's own
menu font cannot ship) in cream `(246,232,204)` spaced by 0.14 em, on the same flat field the
source art carries (sampled, never assumed). The start-up screen's gold `(214,170,96)` flourish
rule under the word — line, two mirrored curls, centre diamond — is deliberately not drawn:
review had the line under the wording out of the artwork, and the banner the game build draws
leaves it out too. If the artwork changes upstream, replace
the `src_` originals and re-run the script; a visual review of the output is part of the change,
not optional. The compositor is deterministic: re-running on unchanged originals reproduces the
slot files byte for byte.

The glyph is `assets/longshot.png`, byte for byte the master the game build reads for its banner.
The `src_` plates are kept for their sizes and their flat field `(24,27,38)` (the logo slot:
transparency); the script no longer trusts anything drawn inside them. When the mark changes,
replace the master and re-run the script; when a plate's size or field changes, redraw that
`src_` plate as bare field.
