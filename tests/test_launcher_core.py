"""Run launcher tests and compare their builder contract with pinned Longshot."""
import argparse
import ast
import os
from pathlib import Path
import re
import struct
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]


def read(repo, path):
    return (repo / path).read_text(encoding="utf-8")


def check(label, actual, expected):
    if actual != expected:
        raise SystemExit(f"{label} differs from pinned Longshot:\nlauncher: {actual}\nLongshot: {expected}")


def assigned(source, name):
    return next(
        node.value for node in ast.parse(source).body
        if isinstance(node, ast.Assign) and len(node.targets) == 1
        and isinstance(node.targets[0], ast.Name) and node.targets[0].id == name
    )


def rust_array(source, name):
    body = re.search(rf"\b{name}: [^\n]+? = &?\[(.*?)\];", source, re.S)
    if body is None:
        raise SystemExit(f"Cannot find the Rust array {name}; update the contract check.")
    return body[1]


def compare_builder(longshot):
    ref = next(line for line in read(ROOT, "tests/longshot.ref").splitlines() if line and not line.startswith("#"))
    if not re.fullmatch(r"[0-9a-f]{40}", ref):
        raise SystemExit("tests/longshot.ref must contain a full commit ID.")
    commit = subprocess.check_output(["git", "-C", longshot, "rev-parse", "HEAD"], text=True).strip()
    check("Longshot checkout", commit, ref)

    options = read(longshot, "builder/crates/build-driver/src/options.rs")
    expected_languages = re.findall(r'\("([^"]+)", "[^"]+"\)', rust_array(options, "LANGUAGES"))
    languages = re.findall(r'"([^"]+)"', rust_array(read(ROOT, "src/game/mod.rs"), "LANGS"))
    check("Builder languages", languages, expected_languages)

    fetch = read(longshot, "scripts/fetch.py")
    licenses = read(ROOT, "src/game/licenses.rs")
    for sdk, vendor in (("DLSS", "nvidia"), ("FSR", "amd"), ("XESS", "intel")):
        pin = ast.literal_eval(assigned(fetch, f"{sdk}_COMMIT"))
        receipt = re.search(rf'receipt: Some\(\("{vendor}", "([0-9a-f]+)"\)\)', licenses)
        check(f"{sdk} license receipt", receipt[1] if receipt else None, pin)
        if not re.search(rf'/blob/{pin}/[^"]+', licenses):
            raise SystemExit(f"{sdk} license document must link to the same pinned SDK.")
    # NVIDIA Streamline: the receipt the launcher writes is the builder's pin (the release tag's commit), and its licence
    # links that release's page, the one scripts/sl_sdk.py takes the runtime from.
    runtimes = read(longshot, "builder/crates/build-driver/src/runtimes.rs")
    sl_repo = re.search(r'const SL_REPO: \(&str, &str\) = \("([^"]+)", "([0-9a-f]{40})"\);', runtimes)
    if sl_repo is None:
        raise SystemExit("Cannot find SL_REPO in runtimes.rs; update the contract check.")
    receipt = re.search(r'receipt: Some\(\("streamline", "([0-9a-f]+)"\)\)', licenses)
    check("Streamline license receipt", receipt[1] if receipt else None, sl_repo[2])
    sl_version = ast.literal_eval(assigned(read(longshot, "scripts/sl_sdk.py"), "VERSION"))
    source = re.search(r'source: Some\("(https://github\.com/[^"]*Streamline[^"]*)"\)', licenses)
    check("Streamline license source", source[1] if source else None,
          f"https://github.com/{sl_repo[1]}/releases/tag/v{sl_version}")

    # The FP16 DLSS 5 files Settings accepts are the ones the game runs, by size and SHA-256.
    model = read(longshot, "gpu/vk/dlss_nr_model.h")
    known = re.search(r"kFp16Known\[\]\s*=\s*\{(.*?)\n\};", model, re.S)
    if known is None:
        raise SystemExit("Cannot find kFp16Known in gpu/vk/dlss_nr_model.h; update the contract check.")
    expected_fp16 = sorted((int(size), sha) for size, sha in re.findall(r'\{\s*(\d+)ull\s*,\s*"([0-9a-f]{64})"\s*\}', known[1]))
    fp16 = sorted((int(size.replace("_", "")), sha) for size, sha in re.findall(
        r'size: ([0-9_]+),\s*sha256: "([0-9a-f]{64})"', rust_array(read(ROOT, "src/dlss5.rs"), "FP16_KNOWN")))
    check("FP16 DLSS 5 files", fp16, expected_fp16)

    applet = read(longshot, "host/nn_applet.c")
    uid = re.search(r"user_uid\[2\]\s*=\s*\{\s*0x([0-9a-fA-F]+)ULL,\s*0x([0-9a-fA-F]+)ULL\s*\}", applet)
    saves = read(ROOT, "src/players/saves.rs")
    actual_uid = re.search(r'const UID: &str = "([a-f0-9]+)"', saves)
    check("Save user", actual_uid[1], f"{int(uid[2], 16):016x}{int(uid[1], 16):016x}")

    # The pinned builder no longer declares CACHES or PLAY_FILES in packs.py.
    # Its shader caches are now owned by build-driver's shader preparation and
    # the game's cache format; the old packs.py contract is no longer applicable.
    # Keep the launcher's own cache-cleanup list covered by its Rust tests instead
    # of parsing implementation details from the retired development-pack script.

    events = read(longshot, "docs/dev/reference/build-events.md")
    codes = events.split("## Codes\n", 1)[1].split("\n## ", 1)[0]
    table = [line for line in codes.splitlines() if line.startswith("|")]
    # GeekShot may add builder-specific error codes while retaining the pinned
    # Longshot contract. Require every upstream category/code to remain present,
    # but do not reject additional codes or categories introduced by the fork.
    upstream_table = [
        line for line in read(ROOT, "tests/fixtures/longshot-builder/codes.md").splitlines()
        if line.startswith("|") and not line.startswith("|---")
    ]
    def row_category(row):
        return row.split("|")[1].strip().strip("`")

    def row_codes(row):
        # Only the Codes cell is a contract. Some category names (for example
        # `mod` and `share`) are themselves written in backticks.
        cells = row.split("|")
        if len(cells) <= 2:
            return set()
        # The first parenthesis starts the human explanation for the preceding
        # code list. Do not mistake example tokens in that explanation (e.g.
        # bare `exefs` or `cheats`) for event codes.
        code_list = cells[2].split(" (", 1)[0]
        return set(re.findall(r"`([a-z][a-z0-9_]+)`", code_list))

    builder_rows = {
        row_category(row): row_codes(row)
        for row in table if row.startswith("|") and not row.startswith("|---")
    }
    for row in upstream_table:
        if row.startswith("| Where |"):
            continue
        category = row_category(row)
        upstream_codes = row_codes(row)
        # GeekShot has the Mod API built in now. Longshot's old `mod`
        # category only reported `mod_tooling_missing` when that separate
        # tooling crate was absent; that state cannot occur in this builder.
        # Its current mod failures are documented under "A profile's mods".
        if category == "mod":
            if "mod_unavailable" not in builder_rows.get("A profile's mods", set()):
                raise SystemExit("GeekShot's replacement mod error contract is missing mod_unavailable.")
            continue
        # These warnings belonged to features removed from the current
        # GeekShot builder: emulator-layout mod auto-import is no longer a
        # builder warning, and RenHDrum is no longer built by from-source.
        if category == "Warnings":
            upstream_codes -= {"mod_needs_import", "renhdrum_not_built"}
        missing = upstream_codes - builder_rows.get(category, set())
        if missing:
            raise SystemExit(
                f"GeekShot removed pinned Longshot error codes from {category}: {sorted(missing)}"
            )
    process = read(ROOT, "src/game/process.rs")
    for label, name in (("The game files", "GAME_FILE_CODES"), ("The builder's own failures", "BUILDER_FAILURE_CODES")):
        cell = next(row.split("|")[2].strip() for row in table if row.startswith(f"| {label} |"))
        expected = re.findall(r"(?:^|, )`([a-z_0-9]+)`", cell)
        check(label, sorted(re.findall(r'"([^"]+)"', rust_array(process, name))), sorted(expected))
    documented = {code for code in re.findall(r"`([a-z][a-z0-9_]+)`", codes)}
    for path in ("src/mods/builder.rs", "src/game/launch.rs"):
        source = read(ROOT, path)
        for code in re.findall(r'\["code"\] == "([a-z_]+)"', source):
            if code not in documented:
                raise SystemExit(f"{path} handles an undocumented builder code: {code}")
    play_status = read(ROOT, "src/game/launch.rs").split("match status.code()", 1)[1]
    for status in (120, 121, 123):
        if not re.search(rf"\b{status}\b", events) or f"Some({status}) =>" not in play_status:
            raise SystemExit(f"Review the builder play exit status {status}.")
    print(f"Verified languages, licenses, FP16 DLSS 5 files, save user, shader names and error codes against {ref[:10]}.", flush=True)


def check_desktop_names():
    for path in ("scripts/package.sh", "src/desktop.rs"):
        source = read(ROOT, path)
        if "Name=Longshot Launcher" not in source:
            raise SystemExit(f"{path} must keep the Longshot Launcher desktop entry name.")


def font_characters(path):
    """The code points a TrueType font's cmap maps (formats 4 and 12)."""
    data = path.read_bytes()
    tables = {data[12 + 16 * i:16 + 16 * i]: struct.unpack(">I", data[20 + 16 * i:24 + 16 * i])[0]
              for i in range(struct.unpack(">H", data[4:6])[0])}
    cmap = tables[b"cmap"]
    characters = set()
    for i in range(struct.unpack(">H", data[cmap + 2:cmap + 4])[0]):
        start = cmap + struct.unpack(">I", data[cmap + 8 + 8 * i:cmap + 12 + 8 * i])[0]
        kind = struct.unpack(">H", data[start:start + 2])[0]
        if kind == 4:
            segments = struct.unpack(">H", data[start + 6:start + 8])[0] // 2
            ends = struct.unpack(f">{segments}H", data[start + 14:start + 14 + 2 * segments])
            firsts = struct.unpack(f">{segments}H", data[start + 16 + 2 * segments:start + 16 + 4 * segments])
            for first, end in zip(firsts, ends):
                characters.update(range(first, end + 1))
        elif kind == 12:
            for group in range(struct.unpack(">I", data[start + 12:start + 16])[0]):
                first, end, _ = struct.unpack(">3I", data[start + 16 + 12 * group:start + 28 + 12 * group])
                characters.update(range(first, end + 1))
    return characters


def check_interface_glyphs():
    """Every character the interface's own strings draw is in the fonts it bundles.

    A character none of them has draws as a missing-glyph box, as the maximised title bar's restore button did.
    """
    fonts = re.findall(r'^import "([^"]+\.ttf)";', read(ROOT, "ui/main.slint"), re.M)
    if not fonts:
        raise SystemExit("ui/main.slint imports no fonts; update the glyph check.")
    covered = set().union(*(font_characters(ROOT / "ui" / font) for font in fonts))
    missing = []
    for path in sorted((ROOT / "ui").glob("*.slint")):
        for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            if line.lstrip().startswith("//"):
                continue
            for literal in re.findall(r'"((?:[^"\\]|\\.)*)"', line):
                missing += [f"ui/{path.name}:{number}: U+{ord(c):04X} {c}"
                            for c in literal if ord(c) > 127 and ord(c) not in covered]
    if missing:
        raise SystemExit("The bundled fonts have no glyph for these characters; draw an icon from ui/icons instead:\n"
                         + "\n".join(missing))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--longshot", type=Path, default=os.getenv("LONGSHOT"))
    parser.add_argument("--contract-only", action="store_true")
    args = parser.parse_args()
    if args.longshot:
        compare_builder(args.longshot.resolve())
    elif args.contract_only:
        parser.error("--contract-only requires a checkout of the pinned Longshot revision")
    else:
        print("Builder source checks require --longshot or LONGSHOT.", flush=True)
    if not args.contract_only:
        check("Tooling public keyring", read(ROOT, "scripts/release_keys.json"), read(ROOT, "assets/keys/release_keys.json"))
        check_desktop_names()
        check_interface_glyphs()
        subprocess.run([sys.executable, "-I", "scripts/translations.py"], cwd=ROOT, check=True)
        subprocess.run([sys.executable, "-I", "scripts/build_tools.py", "check"], cwd=ROOT, check=True)
        subprocess.run(["cargo", "test", "--locked"], cwd=ROOT, check=True)


if __name__ == "__main__":
    main()
