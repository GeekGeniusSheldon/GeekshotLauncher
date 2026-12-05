# Releasing

How a maintainer releases **Longshot** (MagicBeanDev/Longshot) and the **Longshot Launcher**
(MagicBeanDev/LongshotLauncher). This file is the same in both repositories. The design (what a release is, the
channels, signing, `tools.lock`, how the launcher reads it) is in [docs/releases.md](docs/releases.md).

| | Longshot | The launcher |
|---|---|---|
| Repository | [MagicBeanDev/Longshot](https://git.magicbean.dev/MagicBeanDev/Longshot) | [MagicBeanDev/LongshotLauncher](https://git.magicbean.dev/MagicBeanDev/LongshotLauncher) |
| First version | `v3.0.0` | `v1.0.0` |
| What a release ships | the Windows and Linux builders, `tools.lock` | `LongshotLauncher-<v>-windows-x64.exe`, `LongshotLauncher-<v>-linux-x64.AppImage` and the [compatibility downloads](docs/releases.md#installing-the-launcher) |
| Nightly count | commits since the fork, e2a4d45 | commits since the first commit |

Both have the same two channels: **stable** and **nightly**. In the launcher, players pick a channel for their
builds and, apart from it, a channel for the launcher itself (*Settings > Launcher updates*).

Contents:

- [The commands](#the-commands)
- [A nightly](#a-nightly)
- [A stable](#a-stable)
- [A hotfix](#a-hotfix)
- [Pulling a bad release](#pulling-a-bad-release)
- [When CI refuses a tag](#when-ci-refuses-a-tag)
- [Needs a Windows tester (Longshot)](#needs-a-windows-tester-longshot)
- [Bump a tool (Longshot)](#bump-a-tool-longshot)
- [Rotate the key](#rotate-the-key)
- [One-time setup](#one-time-setup)
- [Troubleshooting](#troubleshooting)

Examples below select the launcher explicitly. When working in Longshot, select `--product longshot`.

## The commands

Everything is Tooling's `scripts/release.py` (one file for both repositories; run it from this repository's root. Longshot's
CI clones Tooling at the commit `.tooling-rev` names, the launcher's releases the one [MagicBeanAdmin/Release](https://git.magicbean.dev/MagicBeanAdmin/Release)'s
`tooling-rev` names), and for Longshot's tools `scripts/tools.py`.
`release.py next` and `notes` need git-cliff:

```sh
export GIT_CLIFF=$(python -I ../Tooling/scripts/release.py --product launcher git-cliff ~/.cache/longshot-cliff)   # the pinned git-cliff, checked
python -I ../Tooling/scripts/release.py --product launcher next          # the number the commits call for, the next stable's tag, and its notes
python -I ../Tooling/scripts/release.py --product launcher channels      # what stable and nightly offer now, as the launcher reads them
```

The remote is called `forge` here (`forge.py login`, MagicBeanDev/Tooling's, sets it up; in the launcher's checkout, add
`https://git.magicbean.dev/MagicBeanDev/LongshotLauncher.git` under that name). Only maintainers can push tags.

## A nightly

Nothing to do. Longshot: every push to `main` (every merged pull request) runs `release.yml`. The launcher:
[`launcher.yml`](https://git.magicbean.dev/MagicBeanAdmin/Release/src/branch/main/.forgejo/workflows/launcher.yml) in MagicBeanAdmin/Release looks every 5 minutes, and releases `main` once it has been still
for 5 minutes (hourly while merges keep coming). Either builds, signs, and publishes `nightly-<count>-<commit>` as a
pre-release, then deletes the nightlies past the newest 5.

**If one fails:**

1. Open the run and read the failed step: Longshot's under its *Actions* > *Release*, the launcher's under
   [MagicBeanAdmin/Release's *Actions* > *Launcher*](https://git.magicbean.dev/MagicBeanAdmin/Release/actions).
2. If the problem is in the code, fix it in a pull request; its merge makes the next nightly. If it was the runner or the
   network, use *Re-run* on the run (Longshot), or *Run workflow* with **publish** on (the launcher: its schedule does
   not retry a release that failed).
3. A failed run may leave a **draft** release named after the nightly. Players never see drafts. The next successful run
   of the same commit reuses it; otherwise delete it from *Releases*.

Players on the nightly channel keep the last good nightly until then.

## A stable

A stable is a tag on a commit of `main` that has been tested: normally a nightly's commit that testers played (the
nightly channel is where the next version is tried). There is no release candidate.

1. **Preview.** Run `python -I ../Tooling/scripts/release.py --product launcher next` on an up-to-date `main` (`jj git fetch --remote forge` and
   `jj new main@forge`, or `git fetch forge` and `git switch --detach forge/main`). It prints:
   - the number the commits since the last stable call for (feat: minor, fix and perf: patch, `!` or `BREAKING CHANGE:`:
     major; the first release: `v3.0.0` for Longshot, `v1.0.0` for the launcher);
   - the next tag, e.g. `v3.1.0`;
   - the notes git-cliff will write.

   Read the notes: a wrong title is a wrong line. Fix it before tagging. A title can be edited on the merged pull request
   only for the page; the commit on `main` keeps what was merged.
2. **Before the tag (Longshot).** A tester on Windows plays the commit's nightly
   ([Needs a Windows tester](#needs-a-windows-tester-longshot)), for what CI can't check.
3. **Tag the commit.** The tested nightly's commit (`nightly-<count>-<commit>` names it), or `main` when that is it:

   ```sh
   # git
   git tag -a v3.1.0 -m "Longshot v3.1.0" nightly-412-1a2b3c4d^{}
   git push forge v3.1.0
   # jj: jj does not push tags, so the tag is made and pushed with git (a jj clone is colocated with git)
   jj git fetch --remote forge
   git tag -a v3.1.0 -m "Longshot v3.1.0" "$(jj log -r 'nightly-412-1a2b3c4d' --no-graph -T commit_id)"
   git push forge v3.1.0
   ```

   Or in the web UI: *Releases* > *New release*. Type the tag (`v3.1.0`), choose the target commit, and press
   **Create tag** (the tag only). Do not *Publish release* or *Save draft*: CI makes the release itself, and a release
   made by hand would have none of the files.
4. **What CI does** (Longshot's `release.yml`; for the launcher [`launcher.yml`](https://git.magicbean.dev/MagicBeanAdmin/Release/src/branch/main/.forgejo/workflows/launcher.yml), within 5 minutes of the tag): it checks the tag (`check-tag`: its form, on `main`, above every release, as high as the
   commits call for). It builds both systems' files, writes and signs `SHA256SUMS`, checks the signature with the key the
   launcher trusts, writes the notes with git-cliff (every change since the previous stable), uploads everything to a
   draft, and publishes it. The page has a header above the notes: the launcher's links its own files; Longshot's sends
   players to the launcher of the same channel ([docs/releases.md](docs/releases.md#release-notes)).
   For Longshot, when the commit's nightly is still published (CI keeps the newest 5), `release.py released-as` finds it
   and checks its signed `SHA256SUMS`: the build checks that ship no file (the Windows Vulkan back end, AMD FSR 4) passed
   in its run and are not run again. The files are built again: each carries its version.
5. **Check it.**
   - The run is green, and the release page shows every file, `SHA256SUMS` and `SHA256SUMS.sig`.
   - `python -I ../Tooling/scripts/release.py --product launcher channels` shows the tag on `stable`.
   - Download `SHA256SUMS`, `SHA256SUMS.sig` and the files, and run
     `python -I ../Tooling/scripts/release.py --product launcher verify SHA256SUMS --files <folder>`.
   - In a launcher on the stable channel, Retry offers it.
   - For the launcher: within a minute, `https://longshot.magicbean.dev/download/launcher/stable` goes to it.

A stable's build restores nothing from the runner's cache.

## Checking an old download

Nightlies are pruned, so each release, nightly or stable, also leaves its `SHA256SUMS` and `SHA256SUMS.sig` in the
organization's package store, where nothing prunes them (Longshot's under `longshot-checksums`). Records start with the
first release published after 2026-12-05, which also records every release still up then; one pruned before has none.

```
https://git.magicbean.dev/api/packages/MagicBeanDev/generic/launcher-checksums/<tag>/SHA256SUMS
https://git.magicbean.dev/api/packages/MagicBeanDev/generic/launcher-checksums/<tag>/SHA256SUMS.sig
```

Fetch both for the download's tag into one folder, then run
`python -I ../Tooling/scripts/release.py --product launcher verify <folder>/SHA256SUMS` from this checkout and compare
the file's SHA-256 (`sha256sum`; on Windows `Get-FileHash`) with its line.

- **After a [key rotation](#rotate-the-key)**, an older record is signed by a key `main` no longer has: run `verify` from
  a checkout of a commit before the old key was removed. If that key leaked, its signature alone proves nothing: trust
  the record only if the package store shows it was uploaded before the leak.
- **A tag published twice** also has `<tag>.again-<8 hex>` (the start of that `SHA256SUMS`'s own SHA-256), listed among
  [the package's versions](https://git.magicbean.dev/MagicBeanDev/-/packages/generic/launcher-checksums/versions).

## A hotfix

A bad bug in the current stable `v3.1.0`:

1. Fix it on `main` in a pull request titled `fix: ...` (nothing else merged since? then this is the whole release).
2. `python -I ../Tooling/scripts/release.py --product launcher next` says `v3.1.1` (the patch), or the minor when a `feat` is on `main` since `v3.1.0`.
3. Let its nightly be played quickly (for Longshot, on Windows too), then tag `v3.1.1` on its commit. For an emergency,
   `v3.1.1` can be tagged without waiting.

Releases are only made from `main` (CI refuses a tag elsewhere). If `main` has changes not ready to ship, revert them in a
pull request first, or ship them: there is no release branch.

## Pulling a bad release

Players should not get a version that breaks:

1. On the release page, **Edit** and tick *This is a draft* (or **Delete** it, which keeps the tag unless you delete that
   too). Its channel at once falls back to the version before; launchers that have not updated yet stay where they are.
2. Launchers that already installed it keep it (the launcher never downgrades by itself). Say what to do in an issue and
   in the chat: build the previous version from its channel, or for the launcher, `--rollback`.
3. Fix it and release the next number. Never reuse a version number: launchers that installed it would not see the fixed
   files as an update.

## When CI refuses a tag

The *version* step of Longshot's `release.yml` says why; for the launcher, a warning of the *What to release* job. Nothing was built. Delete the tag (`git push forge :refs/tags/<tag>` and
`git tag -d <tag>`, or *Tags* > delete in the web UI), then:

| The error says | Do |
|---|---|
| `is not vX.Y.Z` | A typo, or Longshot below v3 / the launcher below v1: tag the right name |
| `is not on main` | Tag a commit of `main` (`forge/main`), not of a branch |
| `is not above every release there is` | The number is taken or lower: `release.py next` gives the next one |
| `is lower than the commits since vX call for: at least vY` | A `feat` or a breaking change came in: tag `vY` |
| `no tag ... here` | The tag was pushed without its commit: push `main` first |

To check before pushing: `python -I ../Tooling/scripts/release.py --product launcher check-tag <tag>` (it reads the release list; tag it locally first).

## Windows launcher verification

Run the packaged executable on Windows, exercise portable and installed startup, then upgrade an installed stable copy. Verify that shortcuts launch the selected profile and its saves and mods are available. The CI handoff test exercises the updater under Wine.

## Bump a tool (Longshot)

The builders' tools are in `tools.lock` ([Longshot’s tools.lock reference](https://git.magicbean.dev/MagicBeanDev/Longshot/src/branch/main/docs/dev/reference/releases.md#toolslock)): `windows-x64` lines for Windows, `linux-x64`
for Linux. A bump is a pull request that changes its line:

- **An upstream archive** (e.g. a new llvm-mingw):
  1. Edit the line: version, `sha256` and `size` (from the upstream release page, or download it and run `sha256sum`),
     `prefix` (the folder in the archive), and the upstream URL.
  2. `RELEASE_TOKEN=<your token> python -I scripts/tools.py mirror llvm-mingw`: it downloads the archive, checks it against the
     line, uploads the copy as a new package version (`llvm-mingw-windows-x64`, version `20261201`), and makes its URL the
     line's first (the upstream URL stays as the fallback).
  3. For llvm-mingw, the same release's Linux build too: `LINUX_LLVM_MINGW` in `scripts/builder_package.py` (version,
     folder, `sha256`, size, URL), which CI builds the Windows files with (`tests/test_windows_on_linux.py` checks that
     the two versions match).
  4. `python -I scripts/tools.py check --require`, and open the pull request (`build(windows): llvm-mingw 20261201`).
- **An archive Longshot makes** (Python with new pins, the CPM cache with a new package, the `third_party` prebuilt files,
  the profile):
  ```sh
  python -I scripts/tools.py assemble python --requirements nx2/prompt_requirements.txt --out python.zip
  python -I scripts/tools.py assemble cpm --add <cpm folder> --out cpm.zip   # (its dav1d/<version>: scripts/windows/dav1d.sh <cpm folder>)
  python -I scripts/tools.py assemble third-party --from <an archive with tools/third_party> --out third-party.zip
  python -I scripts/tools.py assemble profile --work work --out profile.zip
  RELEASE_TOKEN=<your token> python -I scripts/tools.py add python 3.14.2-1 python.zip --dest LongshotBuilder/tools/python --prefix python
  ```
  `add` publishes the archive as a new package version (`<name>-<system>/<version>/<sha256>-<name>.zip`, under the
  organization's *Packages*) and writes the line. A version's files never change: new bytes are a new version. Check that nothing made
  from the game is in it (CONTRIBUTING.md): the profile is addresses and counts, never game code.
- **A Linux tool** (LLVM, FFmpeg or dav1d, SDL2, the Vulkan headers, the sysroot): they are all ours, made from
  `scripts/linux/deps.sh`'s pinned downloads, on the system the AppImage is for (Ubuntu 22.04: the sysroot is its C library).
  1. Change the version and its `sha256` pin in `scripts/linux/deps.sh` (a tag archive's pin is what it unpacks to: the
     script prints the new one when it stops).
  2. `scripts/linux/docker.sh tools` (or `scripts/linux/deps.sh tools` in CI's container). It builds the tools into
     `build-linux/docker-deps` and packs each as `tools/<name>.zip`, writing the `tools.py add` lines into
     `tools/add.sh`.
  3. Run the lines of the tools you changed, with your token: `RELEASE_TOKEN=<your token> python -I scripts/tools.py add
     emsdk 23.1.5 build-linux/docker-deps/tools/emsdk.zip --system linux-x64 --dest usr/lib/longshot/emsdk --prefix emsdk`.
     An archive over 100 MB (emsdk) goes through the address without Cloudflare: `FORGEJO_UPLOAD_API=<it>` (One-time
     setup, the upload address).
  4. `scripts/linux/docker.sh` builds the AppImage with the new lines (`appimage.sh` installs them into
     `build-linux/tools`, and `check_player_build.sh` starts a build from the image with them), then the pull request
     (`build(linux): LLVM 23.1.6`).

  The AppImage itself carries Python with `requirements.txt`'s packages and Tk (`deps.sh` without `tools`); a change to
  those is an ordinary pull request.

Uploads over 100 MB (llvm-mingw, both emsdk) go to the address without Cloudflare: `FORGEJO_UPLOAD_API=<it>/api/v1` (One-time
setup, the upload address), from a machine that reaches it. The next release uses the new line; installed versions keep
theirs. Packages are never pruned, so older versions' tools stay downloadable.

## Rotate the key

When the key may have leaked, or on a schedule. The launcher's releases read it, unsealed, from MagicBeanAdmin/Release's
secret `RELEASE_SIGNING_KEY`: replace that one too in step 3.

1. `python -I ../Tooling/scripts/release.py --product launcher keygen <safe folder>` makes `release.pem` and `release.pub.pem` and prints the lines.
2. **The launcher first.** Add the new public key to `assets/keys/release_keys.json`, beside the old one, and
   the same base64 to Longshot's `scripts/release_keys.json`. Release the launcher **signed with the old
   key**. Launchers update to it and then trust both keys.
3. **Then switch.** Wait until most players have that launcher (the stable for a few weeks). Replace the secret
   `RELEASE_SIGNING_KEY_SEALED` with the new `release.pem`, sealed (Longshot's `scripts/ci_secret.sh seal --key seal.key < release.pem`). Remove the old key from both files in a pull request, and release the
   launcher with the new key.
4. A launcher older than step 2 cannot check releases signed with the new key: it says the release is not signed by a
   key it trusts, and the player downloads the new launcher by hand.

If the old key leaked, do steps 2 and 3 at once and say so to players: a release signed by the leaked key could be
anything.

## One-time setup

The launcher's releases need two secrets in [MagicBeanAdmin/Release](https://git.magicbean.dev/MagicBeanAdmin/Release): `RELEASE_SIGNING_KEY`, `release.pem` as it
is, and `PUBLISH_TOKEN`, a token that writes this repository. Don't protect `nightly-*` tags here: the prune deletes
them. The rest, in order, is Longshot's (the org secret and the variables are its own):

1. **The key.** On a PC you trust: `python -I ../Tooling/scripts/release.py --product launcher keygen <safe folder>`. Put the printed line in the launcher's
   `assets/keys/release_keys.json` and in Longshot's `scripts/release_keys.json` (a pull request to each). Keep `release.pem` backed
   up offline. Losing it means a launcher with a new key that every player downloads by hand.
2. **The secret** (MagicBeanDev > *Settings* > *Actions* > *Secrets*): `RELEASE_SIGNING_KEY_SEALED`, `release.pem` sealed with the server's `seal.key` (Longshot's `scripts/ci_secret.sh seal --key seal.key < release.pem`; the server's seal broker hands `seal.key` only to a job of main or a `v*` tag, Longshot's docs/dev/reference/ci.md, Secrets only our runners can open).
   No token secret and no bot account: `release.yml` makes the release with the job's own token (`forgejo.token`, given
   to `release.py` as `RELEASE_TOKEN`), which Forgejo gives write access to its own repository on a push or a tag (never
   on a pull request from a fork). It needs no fallback. Don't protect `nightly-*` tags (*Settings* > *Tags*): that token
   can't delete a protected tag, so the prune would fail. `tools.py` and `release.py` run by hand (`mirror`, `add`,
   `prune`) take your own token as `RELEASE_TOKEN`.
3. **The upload address.** Uploads through Cloudflare are cut at 100 MB, and the builders are larger. Set the variable
   `RELEASE_UPLOAD_API` (organization *Actions* > *Variables*; Forgejo refuses variable names that start with `FORGEJO_`, so the workflow passes it to `release.py` as `FORGEJO_UPLOAD_API`) to the API without Cloudflare, e.g.
   `http://forgejo:3000/api/v1` as the runners reach it on the server's network. Unset, uploads go to
   `https://git.magicbean.dev/api/v1`.
4. **The attachment limits** (Forgejo's `app.ini`): `[attachment] MAX_SIZE` in MB, at least the largest file (2048 now;
   check the AppImage's size after the first build), and `[repository.release] ALLOWED_TYPES` empty, so `.AppImage`, `.exe`,
   `.lock` and `SHA256SUMS` are accepted.
5. **Actions and runners.** Enable Actions on both repositories (*Settings* > *Units*), and register the runners in
   [docs/forgejo-runners.md](https://git.magicbean.dev/MagicBeanDev/Longshot/src/branch/main/docs/forgejo-runners.md)
   (Linux only, for both: Longshot's Windows files are cross-built on Linux).
6. **The tools' packages and `tools.lock`.** Done (2026-11-13): `cpm` with dav1d and `third-party` assembled and added,
   llvm-mingw, python, emsdk and wgpu-native mirrored, the Linux tools added, each a generic package of the organization
   ([Longshot’s tools.lock reference](https://git.magicbean.dev/MagicBeanDev/Longshot/src/branch/main/docs/dev/reference/releases.md#toolslock)). The play profile is optional and there is none yet (`tools.py assemble profile`,
   then `add`, when there is). `python -I scripts/tools.py check --require` must pass: `release.yml` stops in its first
   job, before any build, until it does.
7. **Try it** on a fork, or with a throwaway key first: `LONGSHOT_LAUNCHER_TRUST=<test .pub.pem>` makes a launcher accept a
   release signed with it.
8. **The first releases.** The launcher `v1.0.0` and Longshot `v3.0.0`.

## Troubleshooting

| Symptom | Cause | Fix |
|---|---|---|
| `release.yml` fails at *SHA256SUMS, signed*: "no RELEASE_SIGNING_KEY_SEALED" | the secret is not set or not visible to the repository | One-time setup, step 2 |
| `release.yml` fails at *seal.key, from the seal broker*: "the seal broker gave no key (refused: ...)" | the broker's reason follows: a run that isn't main's or a `v*` tag's | Longshot's docs/dev/reference/ci.md |
| `release.yml` fails at *seal.key, from the seal broker*: "gave no key ()", or curl can't connect | the job ran on a runner that can't reach the broker (only the server's quick runner should carry `deploy`), or `SEAL_BROKER_PIN` doesn't match the broker's certificate | MagicBeanDev/Infra's README, The seal broker |
| ... "not signed by a trusted key" at `verify` | the secret's key is not the one in `assets/keys/release_keys.json` / `scripts/release_keys.json` | put the matching key in the secret, or rotate (above) |
| *Publish* fails with HTTP 413 or a cut connection | an upload over Cloudflare's 100 MB limit | set `RELEASE_UPLOAD_API` (One-time setup, step 3) |
| *Publish* fails with HTTP 400/422 on an upload | the attachment size or type limits | One-time setup, step 4 |
| *Publish* fails with HTTP 401/403 | the job's token is read-only: the run is not a push to this repository (a pull request from a fork, or another repository's workflow) | release from a push or a tag here only |
| *The version* fails: "not above every release there is: <tag>", the tag's own | a run for a version that is out (a re-run of an old tag's run): `check-tag` refuses a tag whose release is published (Tooling#27) | nothing: a version's files never change |
| *The version* fails: "tools.lock is missing: …" or "not in Longshot's store …" | `tools.lock` lacks a tool a builder needs, or names a package file that was not uploaded | Bump a tool (`tools.py add` or `mirror`) |
| A draft is left after a failed run | the run stopped before *Publish* | re-run it (the draft is reused), or delete the draft |
| The launcher: "not signed by a key this launcher trusts" | a release signed with a key the launcher does not have (a new key, or a test key) | release the launcher with the key first (Rotate the key) |
| The launcher offers nothing on a channel | no published release on it, or its newest was refused (the home says why) | `release.py channels`, then check that release's files |
| A launcher does not see a new release | it checks at start and on Retry; a draft is not seen | publish finished? Retry in the launcher |
| `next` or `notes`: "git-cliff is needed" | git-cliff is not on PATH | `export GIT_CLIFF=$(python -I ../Tooling/scripts/release.py --product launcher git-cliff <folder>)` |
| A Windows install fails at a tool | its upstream URL is gone and it has no mirror, or the archive changed | `tools.py mirror <name>` (its copy in Packages), or bump it |
| Too many nightlies | the prune step failed (HTTP 422: a protected `nightly-*` tag) | unprotect `nightly-*` (step 2), or `RELEASE_TOKEN=<your token> python -I ../Tooling/scripts/release.py --product launcher prune` by hand |


To exercise first start against an actual Linux 1.3.1 home, run the following with the published AppImage and the candidate executable. The test verifies the old package digest, opens both launchers on a private display, and checks that the original save and preferences survive the upgrade.

```sh
xvfb-run -a python3 -I tests/test_rust_window.py --published-upgrade /path/to/LongshotLauncher-v1.3.1-x86_64.AppImage /path/to/candidate
```
