# Releases and updates

How Longshot and the Longshot Launcher are released on git.magicbean.dev, and how the launcher finds, checks and installs
them. Longshot maintains its builder-specific [release guide](https://git.magicbean.dev/MagicBeanDev/Longshot/src/branch/main/docs/dev/reference/releases.md).
How to make a release, step by step, is in each repository's **RELEASING.md**.

Longshot's numbers start at **v3.0.0**; the launcher's are its own and start at **v1.0.0**. Nothing here reads or writes
GitHub, and nothing is compatible with Hookshot's 2.x updates (NotRexed/Hookshot's history is Hookshot's).

## In short

| | |
|---|---|
| **A release** | A Forgejo release of the repository: a tag, a page with the notes, and the product's files with `SHA256SUMS` and `SHA256SUMS.sig`. Nothing else: no package registry, no pointer files |
| **Two products** | Longshot releases its **builders** (Windows and Linux). The launcher releases **itself**. Each from its own repository, with its own versions |
| **Two channels each** | `stable` (tag `vX.Y.Z`) and `nightly` (every push to `main`). Read from the release list |
| **One key** | CI signs `SHA256SUMS` with the release key (ECDSA P-256). The launcher has the public key built in |
| **tools.lock** | The builders' build tools, Windows' and Linux's, are not in Longshot's releases: `tools.lock` names each one (URLs, SHA-256, size) |
| **Tags, not release PRs** | A maintainer releases by pushing a tag. CI checks the number against the commits, builds, signs and publishes. Notes by git-cliff |
| **Updates** | The launcher installs and updates the builder of each build, and updates itself, from these releases. The builders and the game look for no update themselves |

## What a release is

Each version is one Forgejo release, made by `.forgejo/workflows/release.yml`:

| Longshot (MagicBeanDev/Longshot) | The launcher (MagicBeanDev/LongshotLauncher) |
|---|---|
| `LongshotBuilder-<v>-windows-x64.zip`: the Windows builder (its setup as `LongshotBuilder.exe`, the builder and Longshot's sources in `LongshotBuilder\`, the third-party code's objects in `LongshotBuilder\tools\third_party_objects`, `tools.lock`, `VERSION`, and `recomplauncher.json` at the top) | `LongshotLauncher-<v>-windows-x64.exe` |
| `Longshot-<v>-x86_64.AppImage`: the Linux builder (the builder, its Python, Longshot's sources, the third-party code's objects in `usr/share/longshot/third_party_objects`, its `tools.lock` and `recomplauncher.json`; the player's build compiles the Vulkan back end); its build tools are not inside | `LongshotLauncher-<v>-linux-x64.AppImage` |
| `tools.lock`: the tools the builders download | |
| `SHA256SUMS`, `SHA256SUMS.sig` | `SHA256SUMS`, `SHA256SUMS.sig` |

`SHA256SUMS` is `sha256sum`'s format, one `<64 hex>  <name>` line per file. `SHA256SUMS.sig` is the base64 of the DER ECDSA
P-256 signature of `SHA256SUMS`'s exact bytes, by the release key. A release's files never change: a fix is the next version.

The third-party code's objects (`nx2/third_party_objects.py`: Eden's shader recompiler, sirit, Dear ImGui, zstd, libopus;
on Windows suyu's code under the WebGPU renderer too) are compiled by the release with the tools a player's build uses
(`tools.lock`'s compiler, sysroot and CPM headers; on Windows the same llvm-mingw release's Linux build), so a player's
first build links them instead of compiling them. Only the sources beside them go into them: nothing of the game's, and
none of the renderer's own files (DLSS, FSR 4 and the play profile are the player's). A build takes one only by its object
key, which names the compiler and what the headers preprocess to: one that does not fit is compiled as before.

Release files are Forgejo attachments: `[attachment] MAX_SIZE` (2048 MB on git.magicbean.dev now) caps each file, and
`[repository.release] ALLOWED_TYPES` must stay empty (every type) for `.AppImage`, `.exe`, `.lock` and `SHA256SUMS`. The
site is behind Cloudflare, which refuses uploads over 100 MB: CI uploads to the organization variable `RELEASE_UPLOAD_API` (`FORGEJO_UPLOAD_API` to `release.py`), the instance's address
without Cloudflare in front, when it is set (RELEASING.md, One-time setup). Downloads are not limited.

CI makes each release with the job's own token (`forgejo.token`, given to `release.py` as `RELEASE_TOKEN`), with no
secret and no bot account: on a push or a tag in the
repository, Forgejo 17 gives it write access to that repository's every unit and to no other repository
(`routers/api/v1/permissions/repo_access.go`; read-only for a pull request from a fork). That covers every call
`release.py` makes: create a release, upload its files, edit and publish the draft, delete a nightly's release and its tag
(a tag that isn't protected). Each repository releases into itself only, so no other token or fallback is needed. The token ends with
the job. Forgejo 17 ignores a workflow's `permissions:` key, so the workflows have none.

## The channels

The channels are read from the repository's release list (`GET /api/v1/repos/<repo>/releases`), by the same rules in the
launcher (`Core/ReleaseManifest.cs`, `Newest`) and in `scripts/release.py` (`newest`, `channels`):

| Channel | Offers | For |
|---|---|---|
| `stable` | the newest `vX.Y.Z` that is published and not a pre-release | playing |
| `nightly` | the newest `nightly-<count>-<8 hex>` that is published, by its count | every change, untested |

- A **draft** is on no channel. CI creates each release as a draft, uploads every file, and publishes it last, so a run
  that fails half way shows players nothing.
- **Pulling** a bad version is deleting its release, or setting it back to a draft: its channel then offers the one before
  by itself.
- The **nightlies** past the newest 5 are deleted, with their tags, by the run that makes a new one. Nothing else is pruned.
- A push to `main` whose commits since the newest nightly put nothing in its notes (only `ci:` or `chore:`, which
  cliff.toml skips) makes **no nightly**: `release.py nightly-news` says no. The next one comes with what follows.
- Anything else in the list is on no channel: a 2.x tag, a git describe name, an old release candidate (`vX.Y.Z-rc.N`:
  there were some before the channel was dropped). (The builders' tools are not releases:
  they are packages, below.)
- A nightly's count is the number of commits: for Longshot since the fork (e2a4d45, "Rename the project to Longshot"), for
  the launcher since its first commit.

**Each build has its channel, and the launcher has its own.** In the launcher, *Settings > Channel for new builds* picks
the channel a new build follows (each build keeps its own). *Settings > Launcher updates* picks the channel the launcher
updates **itself** from: LongshotLauncher's stable or nightly, independent of any build's. It defaults to the channel
of the launcher the player installed (a stable launcher follows stable).

**No downgrades, no replays.** There is no pointer file to replay: the list is what it is. The launcher never updates a
build or itself to a lower version than the one it has on that channel, and never goes down by itself; going down is the
player's choice (building another channel's version, or `--rollback`). A server that serves an old list can only hold
updates back, not undo them.

## Signing

One release key signs every release of both products, in CI, from the organization secret `RELEASE_SIGNING_KEY_SEALED`, which only the
server's runner (label `deploy`) can open (Longshot's docs/dev/reference/ci.md, Secrets only our runners can open).

1. CI writes `SHA256SUMS` over the release's files, signs it (`scripts/release.py sign`), then checks the signature with
   the key the launcher is built with (`verify`, from `Core/ReleaseTrust.cs` or Longshot's `scripts/release_keys.json`):
   a key the launcher does not trust stops the release in CI, not in every player's launcher.
2. The launcher checks the signature of `SHA256SUMS` with its built-in key (`SignedSums`), then each file it downloads
   against the SHA-256 `SHA256SUMS` gives, and, for the Windows builder, each tool against the SHA-256 `tools.lock` gives.
   A release without a valid signature is refused, and the window says why.

**Why ECDSA P-256:** the launcher checks signatures with .NET's own crypto (no package; .NET 10 has no Ed25519), and CI and
maintainers sign with the `openssl` command line, so `scripts/release.py` needs no Python package. Hand-written signature
code is how updaters get broken.

**Why one key in CI:** it is simple and every release, nightlies included, is signed the same way. The risk is a leaked
secret or runner: the key would then sign anything. A second, **offline** key for stables only (the launcher requiring it
for `vX.Y.Z`) can be added later without changing the files: a second signature file beside `SHA256SUMS.sig`.

Rotating the key: RELEASING.md, "Rotate the key".

## tools.lock (Longshot)

The builders need build tools that are not Longshot's own code. Windows (`windows-x64` lines): llvm-mingw, Python with the
prompt packages, the CPM cache (FFmpeg, Vulkan and SPIR-V headers, VMA, dav1d), the prebuilt files of
`third_party` (a64emit.dll, lld-link.exe, SDL2/SDL3, zbic.dll). No play profile is among them: play profiles are
committed in `assets/profiles/`. Linux (`linux-x64` lines): LLVM's clang
and lld (`emsdk`), the glibc 2.35 `sysroot`, `ffmpeg` with dav1d, `sdl2` and the Vulkan, SPIR-V and VMA headers (`cpm`).
Windows has no `emsdk`: its build takes clang, lld and the LLVM tools from `llvm-mingw` (`tests/test_windows_toolchain.py`).
They are not in the release: `tools.lock` names them.

```
tool <name> <version> <system> <sha256> <size> <dest> <prefix> <url> [<url> ...]
tool llvm-mingw 20261104 windows-x64 5521…40f 191037046 LongshotBuilder/tools/llvm-mingw llvm-mingw-20261104-ucrt-x86_64 https://git-cdn.magicbean.dev/api/packages/…-llvm-mingw.zip https://git.magicbean.dev/api/packages/…-llvm-mingw.zip https://github.com/mstorsjo/…
```

- **Installing.** The Windows builder's setup (`builder/setup/setup.c`), the Linux AppImage (`builder/linux/linux_tools.py`)
  and the launcher (`Core/ToolsLock.cs`, `Toolchains`) download each tool of their system from the first URL that answers
  with the right bytes. They check its size and SHA-256 and unpack the archive's
  `<prefix>` folder as `<dest>` in the install. A `<dest>` the builder already has (the Windows zip's
  `LongshotBuilder/tools/third_party`, the sources the `third-party` tool's prebuilt files go among) gets the tool's files
  merged in, file by file; a file both have is refused, never replaced. A tool another installed version has, with the
  same SHA-256 and unpacked the same way, is taken from it and not downloaded again (the Windows setup excepts a merged
  tool: it comes from its archive each time). `scripts/tools.py install` does the same, for CI and developers.
- **Where the archives are: Packages.** Every tool is downloaded first from Longshot's copy, a file of a **generic
  package** of the MagicBeanDev organization (its *Packages* tab): the package `<name>-<system>` (`cpm-windows-x64`,
  `cpm-linux-x64`: a tool's Windows and Linux builds have versions of their own), its version the tool's, the file
  `<sha256>-<name>.zip`, at `https://git.magicbean.dev/api/packages/MagicBeanDev/generic/<name>-<system>/<version>/<file>`.
  Forgejo keeps packages in Cloudflare R2, and `git-cdn.magicbean.dev` serves the same paths from Cloudflare's edge
  (cached), so a tool's first URL is its `git-cdn.magicbean.dev` link and its second the same file on git.magicbean.dev
  (`scripts/tools.py check --require` holds both, in that order). Anyone downloads them with no account. A package version's files never change (Forgejo refuses a second upload of a
  name), and nothing prunes them, so an older version's tools stay downloadable. Where an archive came from (upstream for
  llvm-mingw, NotRexed/Hookshot's `builder-parts` release for those taken from Hookshot) is its fallback URL, so no install
  depends on a repository we do not control alone. An archive Longshot makes itself (the CPM cache with dav1d, the
  prebuilt `third_party` files, the Linux tools) is only in Packages, put there by `scripts/tools.py`.
- **Bumping a tool** is a pull request that edits `tools.lock`, with the archive uploaded by `scripts/tools.py mirror`,
  `add` or `assemble`: a new package version, then the line (RELEASING.md, "Bump a tool"). The release workflow refuses a
  `tools.lock` whose package files are not there with their size and SHA-256, or that lacks a tool the
  builder needs (`tools.py check --require`), in its first job, before anything is built.
- **Today's lock.** Windows: Python is taken as it is from Hookshot v2.1.0's Windows builder
  (NotRexed/Hookshot's `builder-parts` release), with its SHA-256; llvm-mingw is upstream's; the CPM cache is Hookshot
  v2.1.0's with dav1d added (`scripts/windows/dav1d.sh`), and `third-party` the prebuilt files of Hookshot v2.1.0's
  `third_party` part (`assemble third-party`). Linux: `scripts/linux/deps.sh tools`'s. The lock has no play profile:
  play profiles are committed in `assets/profiles/`.
- **Linux.** The AppImage carries only the builder: its Python (the tools' download and `make_game.py` run on it,
  and its packages follow `requirements.txt`, which changes with the version), and Longshot's sources (the player's build
  compiles the Vulkan back end from them). Each `linux-x64` tool's `dest` is where the AppImage had it
  (`usr/lib/longshot/emsdk`, `usr/share/longshot/cpm`, ...). The launcher unpacks them beside the unpacked AppImage, as on Windows. An AppImage started by itself
  (`builder/linux/AppRun`) finds them there, or in the launcher's copy of the same version, or in
  `$XDG_DATA_HOME/longshot/builder/toolchains/<v>/`; what is missing its first `--cli` downloads there, its progress on
  stderr, linking a tool another version there has. Once there, no connection is needed.
  `scripts/linux/deps.sh tools` makes the Linux archives from its pinned downloads (`scripts/tools.py pack`: modes and
  relative links kept).

## How the launcher reads it

`Core/Releases.cs`, `ReleaseManifest.cs`, `ReleaseTrust.cs`, `LongshotBuildRelease.cs`, `ToolsSource.cs`, `Toolchains.cs`,
`SelfUpdate.cs`, `StableSwitch.cs`:

1. **At start, and on Retry.** It reads Longshot's release list and its own. For each of Longshot's channels and for its
   own launcher channel, it takes the newest version (rules above). It opens that release's `SHA256SUMS` and checks the
   signature. A channel whose newest release is refused offers nothing, and the home says why.
2. **Builds.** Each build is offered its channel's newest Longshot version when that is newer.
   - The nightly launcher installs only a release's `longshot-builder`: the file its signed manifest,
     `longshot-builder-<v>-<system>.json`, names (whole, or from a zstd delta of one it keeps), checked by its SHA-256,
     into `<home>/toolchains/<v>.part`, renamed when complete. A release with no manifest was made for `make_game.py`,
     the old builder: the launcher refuses to build it and says to use the stable Longshot Launcher; the
     `LongshotBuilder-<v>-windows-x64.zip`, the AppImage and `tools.lock` are the stable launcher's.
3. **Itself.** The launcher's own channel offers a newer launcher, or, after the player picked another channel, that
   channel's newest. *Update the launcher* downloads it beside the current file as `<name>.new` and checks it against
   `SHA256SUMS`. It starts it with `--self-check` (it must print `LongshotLauncher <version>` and exit 0 within a minute),
   then swaps the files:
   - Linux: one `rename()` over the AppImage.
   - Windows: the running exe is renamed aside, then the new one moved in; on failure the old one is put back.

   It then starts the new launcher and closes. `--rollback` puts the previous launcher back (`<name>.old`). A build from a
   checkout is `dev` and never updates itself.

### Installing the launcher

The Rust launcher ships one program per platform. Download `LongshotLauncher-<v>-windows-x64.exe` on Windows or
`LongshotLauncher-<v>-linux-x64.AppImage` on Linux. On first launch, choose where the program and its data should live.

| Choice | Where files go |
| --- | --- |
| Install on Windows | The program goes in `%LOCALAPPDATA%\Programs\LongshotLauncher`, with a Start menu shortcut and an Apps & features entry. |
| Install on Linux | The AppImage goes in `$XDG_DATA_HOME/longshot`, normally `~/.local/share/longshot/LongshotLauncher.AppImage`. The installer adds an applications menu entry. |
| Use the download portably | A `Longshot` folder beside the program contains `.portable`, `data/` for profiles, saves, mods and versions, and `cache/` for generated build files. Move the program and this folder together. |

Existing portable installations keep their data location. Windows recognizes the `portable` file beside the executable
and its `LongshotLauncher-data` folder. Linux recognizes an existing `<AppImage>.home` folder. Package-managed copies
receive launcher updates through their package manager.

**Compatibility downloads.** Releases also publish the Windows executable under its old `-windows-x64-setup.exe`
name, a `-windows-x64-portable.zip` containing that same executable, and the AppImage under its old `-x86_64.AppImage`
name. Older launchers and permanent download links can continue using these assets. Extracting the ZIP into a fresh
folder opens the same install choice.

**Switching tracks.** Choose Stable or Nightly in Settings → Launcher to check that channel. When a compatible version
is available, choose **Install and restart**. An installed copy or a legacy portable copy can switch to an older release
using its original asset name. A new portable copy checks whether the target release understands its data layout. When a
stable release predates that layout, Settings explains the limitation and directs the player to an installed copy.

`LONGSHOT_LAUNCHER_TRUST=<public key .pem>` trusts one more key, to try a release signed with a test key.

## CI

Both repositories have the same workflows in `.forgejo/workflows/`, on Forgejo Actions:

| Workflow | Longshot | The launcher |
|---|---|---|
| `ci.yml` | every pull request and push to main: the PR title, every game-free check (`tests/run_all.py`, on Linux) | the PR title, compile, `test_launcher_core.py`, `test_release.py` |
| `release.yml` | tags `v*` and pushes to main: the version, the two builders (`build-linux.yml`, `build-windows.yml`), sign and publish | tags `v*` and pushes to main: the version, the launcher (`scripts/package.sh`), sign and publish |
| `third-party.yml` | the third_party rule (`scripts/check_third_party.py`) | (none) |

Longshot also keeps `build-linux.yml` and `build-windows.yml` (also run on pull requests that change code) and
`vulkan-dlss.yml` (the upscalers' build checks). A tag on a commit CI has released already (its nightly) is still built
again, since every file carries its version (a release never ships a file that names
another), but `release.py released-as` finds that release, checks its signed `SHA256SUMS` (one that does not check stops
the run), and the build checks that ship no file and passed in its run are not run again. Every job runs on Linux: Longshot's Windows files are cross-built there,
and what only Windows can check is a tester's (RELEASING.md, *Needs a Windows tester*). The runners are in Longshot's [docs/forgejo-runners.md](https://git.magicbean.dev/MagicBeanDev/Longshot/src/branch/main/docs/forgejo-runners.md).

## The version a tag must have

Pull requests are squash-merged, and their titles are Conventional Commits, so the commits on `main` say what changed. For
a tag, `scripts/release.py check-tag` (in `release.yml`, before anything is built) refuses:

- a name that is not `vX.Y.Z` of the product's numbers;
- a tag that is not on `main`;
- a tag that is not above every release there is;
- a number lower than the commits since the last stable call for:

| Since the last stable | At least |
|---|---|
| a `!` after the type (`feat(vk)!:`) or a `BREAKING CHANGE:` footer | the next major (`v4.0.0` after `v3.2.1`) |
| a `feat` | the next minor (`v3.3.0`) |
| `fix`, `perf`, or anything else | the next patch (`v3.2.2`) |

The first release of each product only needs its first number (Longshot `v3.0.0`, the launcher `v1.0.0`).
`python -I ../Tooling/scripts/release.py next` prints the number and the notes before tagging.

## Release notes

git-cliff writes them at release time from the commit titles since the previous tag, with the repository's `cliff.toml`.
For a stable, that is since the previous stable. A nightly after the first has two lists: its own, headed
`## <tag> (<date>), new since <nightly>`, the commits since the nightly before; then `## Earlier changes (since <stable>)`,
what came since the last stable in one list (`release.py notes`). The headings are Features,
Fixes, Performance, Reverted, Documentation, Code, Build and Tests; `ci` and `chore` are left out. The notes go on the
release page only: nothing is committed back to `main`, and there is no changelog file to keep up (Hookshot's is in
NotRexed/Hookshot).

`release.py publish` puts a header above the notes (`release_page`), so a player who lands on a release page downloads the
right thing:

- **The launcher's releases** start with big download links to that release's own files: *Download for Windows* (the
  launcher), *Download for Linux* (the AppImage), and a small link to the portable zip, all through git-cdn.magicbean.dev
  (the same paths as git.magicbean.dev, from Cloudflare's edge).
- **Longshot's releases** start with "To play, get the Longshot Launcher": the same big links, to the newest launcher of
  the **same channel** (a nightly to the launcher's nightly, a stable to its stable) through the links
  below, then "Don't download the files below": they are the builders the launcher installs.

## Download links

Forgejo's `/releases/latest` covers stable only. longshot.magicbean.dev (the Longshot website, `website/worker/index.ts` in MagicBeanDev/Longshot) has permanent links to
the newest launcher of each channel, read from LongshotLauncher's release list by the rules above (cached 60 seconds):

| Link | Goes to |
|---|---|
| `https://longshot.magicbean.dev/download` | a page: the launcher for the visitor's system, from the best channel there is, and every channel |
| `https://longshot.magicbean.dev/download/launcher/<os>` | that file of the best channel there is: stable, else nightly |
| `https://longshot.magicbean.dev/download/launcher/<channel>` | the channel's newest release page |
| `https://longshot.magicbean.dev/download/launcher/<channel>/<os>` | that file of the channel's newest release |

`<channel>` is `stable` or `nightly`; `<os>` is `windows` (the executable), `windows-portable` (the zip) or `linux` (the
AppImage). A channel with no release yet answers with a page that says so and offers the newest there is. The READMEs'
download buttons and Longshot's release pages use these links; there are none for Longshot's builder files, which only
the launcher downloads.

## RecompLauncher (Longshot)

[RecompLauncher](https://recomplauncher.com) is the other way to install Longshot. It installs a recomp from a release
file, then runs its `recomplauncher.json` (the game it needs, how to build and start it). Longshot keeps that file
(`recomplauncher.json`, `tests/test_recomplauncher_json.py`) inside both builders, which are the same files the launcher
installs:

| File | What RecompLauncher does with it |
|---|---|
| `LongshotBuilder-<v>-windows-x64.zip` | *prepare* runs `LongshotBuilder.exe --cli --prepare --game <your copy>`: the setup installs the builder and the tools of the `tools.lock` beside it (no release lookup), then builds; *start* runs it with `--play` |
| `Longshot-<v>-x86_64.AppImage` | the same `--cli --prepare` and `--play` |

**What RecompLauncher cannot do yet.** It finds releases only on GitHub. Its guide says it "installs and updates your recomp
straight from your GitHub releases", its `repo` is a GitHub `owner/name`, and its schema has no field for another forge or
a URL. So `recomplauncher.json` names no `repo`, and RecompLauncher cannot find Longshot by itself. It needs either a
GitHub repository that mirrors these releases (there is none), or Forgejo support in RecompLauncher (a request to its
makers). Until then a player can add a downloaded zip or AppImage to RecompLauncher by hand, as a local build.

So there are two ways to install: **the Longshot Launcher** (recommended: it follows channels, checks signatures and
updates everything), or **RecompLauncher**, with the same builder files.

## Why this design

- **Forgejo releases, not a package store and pointer files.** A release is what Forgejo already shows people: a tag, notes
  and files. The channels follow from the list, so there is nothing else to publish, keep in step or replay. Drafts make a
  release appear all at once.
- **A signature on the checksums.** HTTPS says a file came from git.magicbean.dev. A stolen token, a compromised runner or a
  mistake on the server would otherwise reach every player's PC, and the launcher runs what it installs. One signature
  over `SHA256SUMS` covers every file, however large.
- **tools.lock, not the tools in every release.** The tools change rarely and weigh gigabytes. A lock file in the repository
  says exactly which bytes each version needs; reviewers see a tool change as a one-line diff; installs share a tool
  across versions; and a release holds only Longshot's own files.
- **Tags and computed numbers, not release PRs.** A maintainer tags; CI checks the number against what was merged and
  writes the notes. Nothing is committed back to `main`, so there is no release branch or bot commit to review.
- **The builders do not update themselves.** One updater, the launcher's, with one set of rules, instead of three (the
  game, the Windows builder, the Linux builder). The builders have no window any more; their `--cli --update <folder>`
  rebuilds a game with their own tools.
