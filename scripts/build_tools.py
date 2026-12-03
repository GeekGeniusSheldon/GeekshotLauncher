"""vendor/build-tools, the launcher's copy of Longshot's builder/crates/build-tools (the one that reads tools.lock, installs
its tools and compiles a commit's builder), made and checked. Python's standard library only.

    python -I scripts/build_tools.py check [--longshot <checkout>]
    python -I scripts/build_tools.py update --longshot <checkout>

`check`: every file of the copy is the one its SOURCE lists by its SHA-256, and no other is there; with --longshot, also
the ones of that checkout. `update` makes the copy again from a checkout and writes SOURCE: the files, and rustfmt.toml,
Longshot's own (its lines are longer than the launcher's). The copy is never edited here: a change is Longshot's, then
this. A copy, not a git dependency: cargo would clone Longshot whole, at a commit its development branch may rewrite.
"""
import argparse
import hashlib
import os
import shutil
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
COPY = os.path.join(ROOT, "vendor", "build-tools")
CRATE = os.path.join("builder", "crates", "build-tools")
NOTE = "SOURCE"
HEAD = "# Longshot's builder/crates/build-tools, copied by scripts/build_tools.py: never edited here.\n"


def files(folder):
    """{path from folder, '/'-separated: SHA-256} of the crate's files under it (none of a build's: target/, Cargo.lock)"""
    found = {}
    for top, dirs, names in os.walk(folder):
        dirs[:] = [d for d in dirs if d != "target"]
        for n in names:
            if n == "Cargo.lock":
                continue
            path = os.path.join(top, n)
            with open(path, "rb") as f:
                # (a checkout on Windows may have CRLF line ends)
                data = f.read().replace(b"\r\n", b"\n")
            found[os.path.relpath(path, folder).replace(os.sep, "/")] = hashlib.sha256(data).hexdigest()
    return found


def longshots(checkout):
    """The files of the copy as a Longshot checkout has them, {path: its file there}"""
    crate = os.path.join(checkout, CRATE)
    if not os.path.isdir(crate):
        sys.exit("%s is no Longshot checkout with %s" % (checkout, CRATE))
    out = {rel: os.path.join(crate, rel) for rel in files(crate)}
    out["rustfmt.toml"] = os.path.join(checkout, "rustfmt.toml")
    return out


def listed():
    with open(os.path.join(COPY, NOTE), encoding="utf-8") as f:
        return dict(reversed(line.split("  ")) for line in f.read().splitlines() if line and not line.startswith("#"))


def check(checkout):
    here = files(COPY)
    here.pop(NOTE, None)
    want = listed()
    if checkout:
        theirs = {}
        for rel, path in longshots(checkout).items():
            with open(path, "rb") as f:
                theirs[rel] = hashlib.sha256(f.read().replace(b"\r\n", b"\n")).hexdigest()
        if theirs != want:
            differ = sorted(k for k in theirs.keys() | want.keys() if theirs.get(k) != want.get(k))
            sys.exit("vendor/build-tools is not that Longshot's: %s (scripts/build_tools.py update)" % ", ".join(differ))
    differ = sorted(k for k in here.keys() | want.keys() if here.get(k) != want.get(k))
    if differ:
        sys.exit("vendor/build-tools is not what its SOURCE lists: %s" % ", ".join(differ))
    print("vendor/build-tools: %d files as listed" % len(here))


def update(checkout):
    theirs = longshots(checkout)
    if os.path.isdir(COPY):
        shutil.rmtree(COPY)
    for rel, path in theirs.items():
        to = os.path.join(COPY, rel)
        os.makedirs(os.path.dirname(to), exist_ok=True)
        with open(path, "rb") as f, open(to, "wb") as g:
            g.write(f.read().replace(b"\r\n", b"\n"))
    with open(os.path.join(COPY, NOTE), "w", encoding="utf-8", newline="\n") as f:
        f.write(HEAD + "".join("%s  %s\n" % (sha, rel) for rel, sha in sorted(files(COPY).items()) if rel != NOTE))
    check(checkout)


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("what", choices=("check", "update"))
    p.add_argument("--longshot", help="a Longshot checkout")
    a = p.parse_args()
    if a.what == "check":
        check(a.longshot)
    elif not a.longshot:
        p.error("update needs --longshot")
    else:
        update(a.longshot)


if __name__ == "__main__":
    main()
