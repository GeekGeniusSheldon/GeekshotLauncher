# Pull request builds

Open Versions and add a version to select a Longshot pull request (or main). The launcher builds that commit on your PC,
**by its own builder**: it gets the commit's source, the toolchain the source pins, compiles the source's
`longshot-builder`, and that builder makes the version. Nothing is built or published by CI for it, and no nightly is
needed.

## What happens, step by step

The progress says which step it is on ("step 1 of 4" ... "step 4 of 4"). Code is `src/game/local_builder/`.

The launcher gets the source and the tools with Longshot's own `build-tools` crate, which that builder uses too: a copy of
it in `vendor/build-tools`, made and checked by `scripts/build_tools.py` (a copy, not a git dependency: cargo would clone
all of Longshot, at a commit its development branch may rewrite). A change to it is made in Longshot, then
`scripts/build_tools.py update --longshot <checkout>`.

1. **The source.** The commit's archive from `git.magicbean.dev` (the API's, by the commit's full hash), or one a caller
   made (a stack of pull requests), unpacked under the builder's rules: plain files and folders only, the top folder taken
   off, nothing outside the folder, nothing twice, at most 2 GB, and the archive's pax `comment` must name the commit asked
   for. A commit too old to build is refused, with the reason.
2. **The tools the source's `tools.lock` names** for this system: Rust, the C and C++ compiler with its sysroot or headers,
   FFmpeg, glslang, shaderc and the rest, each checked by its size and SHA-256 before it is unpacked. Where a tool may
   come from is the launcher's list (Longshot's package store, and `static.rust-lang.org` and glslang's GitHub releases
   for those two), never the source's. Another commit with the same pins downloads nothing.
3. **That source's `longshot-builder`, compiled once**, as the release compiles it (`dist`, its flags, none of your Rust
   or C settings), from the crates its `Cargo.lock` pins. A builder that needs a C++ runtime library no PC has is refused.
   It is kept by the commit. Its `info` must say protocol 2 before it is run for anything else.
4. **That builder's `from-source --self --archive`**, with the same archive: it makes the version folder of itself with
   the commit's plan. The builder's own events are the progress. The result is a version folder like any other, with
   `source.json` of the builder's.

Everything is in `<cache>/from-source/`, 8 GB at most: the least recently used goes first, never what a build uses.
The cap is applied before the builder's compile and again once the version is built (skipped then if another build
holds the folder). Settings › Storage lists the folder as "Builds from source" with its size and a Remove, and the data
cleanup takes it too; both wait for no build to hold its locks (`launcher.lock`, `longshot-builder.lock`).

A cancel stops whatever is running and everything it started (a process group; a job on Windows). A step that stops says
which step, in the error card with its details and Copy: "This pull request's source could not be got", "The toolchain
this pull request pins could not be got", "This pull request's builder did not compile" (with the end of cargo's output),
"This pull request is too old to build" or, for one newer than this launcher, "This launcher can't build this pull
request". Main's say "this version". **Try again** goes back to the first thing
not done, so a download that finished is kept.

**Old commits.** A commit whose `tools.lock` does not name every tool, or whose builder has no `from-source --self`
protocol, is refused as too old: update it, or pick a newer one. One whose builder speaks a newer protocol (it says in
`builder/crates/longshot-builder/src/info.rs`) asks to update the launcher.

## What the PC needs

Nothing but the internet and the disk: no compiler, linker, archiver, CMake, Ninja, Python, git, zstd or xz, on Linux or
Windows (Linux has `/bin/sh`). What it costs: the first build of a commit downloads about 245 MB of tools and the crates its Cargo.lock pins, and
keeps about 6.5 GB in `from-source/` (4.2 GB of it the builder's compile); it took about 4 minutes on a 24-thread
desktop (1 minute for the tools, 1 for the builder's 917 crates, 1.5 for the version). The same commit again took 41 s.

## Trust

This is **not** a check of trust. The source, the Rust, the tools and the crates are the commit's own pins, each checked
against what that commit says, and the builder is compiled from that code: a pull request's build scripts and procedural
macros run on your PC while it compiles, and what it builds runs with your account's permissions. The launcher shows the
warning below and, for code no BigBean has approved, asks for the pull request's number before it builds. Nothing is
sandboxed. Export any saves you want to keep separately from the active profile before trying a development build.

## Older processors

Longshot's prebuilt versions (stable, nightly and earlier releases) are built for x86-64-v3: they need AVX2, FMA,
BMI1, BMI2, MOVBE, LZCNT and F16C, and an OS that enables AVX. The launcher reads these with `cpuid` at start-up
(`src/cpu.rs`); the launcher itself is built for plain x86-64, so it runs on any PC. On a processor without them, Add
version offers only the main branch and pull requests, and the first start says so once (remembered as
`oldCpuNoticeSeen` in the launcher's settings). Their builder is the commit's own, which the launcher compiled on the PC, and it
builds the game on the PC. Main and pull requests are not tested releases. A release
build on such a processor stops with the builder's `cpu_too_old` error. `LONGSHOT_LAUNCHER_FAKE_OLD_CPU=1` makes the
launcher act as if the processor had no AVX2, FMA or BMI2.

Type a pull request's number or link, or pick one from the list under it. The launcher looks the number up once you stop typing for a moment, or at once when you press Enter or leave the box. The list then shows that pull request, or says why it can't be built: merged, closed, no such pull request, or open but not listed for building yet.

Review the author, revision and warnings before confirming. Pull request builds run contributor code with your account’s permissions. For unreviewed code the launcher asks you to confirm the pull request number. A new head commit must be reviewed again.

Export any saves you want to keep separately from the active profile before trying a development build. Use Versions to switch back to an installed release.
