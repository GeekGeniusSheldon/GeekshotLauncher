# Launcher CI

Forgejo checks pull requests, pushes to `main`, and manual runs. The path check reads the base revision on a pull request. Changes confined to documentation skip the build. The lint job checks the workflows, shell scripts, tracked JSON and secrets.

## Rust and Slint checks

The Linux job installs the pinned Rust toolchain on Ubuntu 24.04, checks formatting, runs Clippy with warnings as errors, and runs the locked test suite. It also runs the pinned Tooling release tests and verifies the signed v1.3.0 and v1.3.1 manifests with the launcher’s production public keyring. Cargo registry downloads are cached by toolchain version and `Cargo.lock`. Only successful builds on `main` populate that cache.

Packaging builds one Windows x64 executable and one Linux x64 AppImage with `scripts/package.sh`. The release also includes the older setup, portable ZIP and AppImage filenames for existing updaters. The Windows executables link their compiler runtime statically using Longshot’s pinned LLVM-MinGW. The Linux linker targets glibc 2.27, the v1.3.0 baseline. The packaged GUI starts on an isolated X display with synthetic settings and save bytes. The first-run tests exercise both install modes and reopen the download to check that the choice persists.

The compatibility job compares the pinned sources of v1.3.0 (`3af691ed6deedba39d3776bf7a7e80f2dbc09fca`) and v1.3.1 (`23a9e6d5625329487ba279a9b0c38b1195da527c`). The only changes in Core concern build registration and leftover folders. The job compiles the shared updater from v1.3.1 and checks that both predecessors offer each candidate asset. Its Linux and Windows processes verify fixture-signed metadata, stage the new files, run their self-checks and swap them into place. The Windows process runs under WineHQ 11.22 on Ubuntu Noble and exercises both setup and portable packages. Rust rollback must restore the previous file byte-for-byte.

To verify a genuine predecessor locally, verify its signed manifest with the production release tool and check the original executable against the manifest. Set `HANDOFF_ORIGINAL_LINUX` and/or `HANDOFF_ORIGINAL_WINDOWS` to its absolute path before running the handoff. `HANDOFF_ORIGINAL_TAG` defaults to `v1.3.1` and can be set to `v1.3.0`. The harness copies each supplied binary into the temporary test directory and checks its version before the swap and again after rollback.

With Rust, Wine, Xvfb and the .NET 10 SDK for the previous updater installed, run:

```sh
rustup target add x86_64-pc-windows-gnullvm
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
scripts/package.sh v2.0.0 target/rust-candidate
tests/update_handoff/run.sh v2.0.0 target/rust-candidate target/handoff-run
```

Packaging requires an x86_64 Linux host with pkg-config, binutils, fontconfig and libudev development packages. `scripts/ci-rust-toolchain.sh` installs the CI prerequisites on Ubuntu or Debian. Packaging downloads and checks its compiler and AppImage tools. Offline builds can supply an unpacked LLVM-MinGW via `LONGSHOT_LLVM_MINGW`, Zig 0.17.0 via `ZIG`, and the pinned AppImage binaries via `APPIMAGETOOL` and `APPIMAGE_RUNTIME`.

## Launcher updates

The Rust updater selects a release on the configured channel, verifies its signed checksums and stages the package before replacing the installed launcher. The selection and installation code is in [src/update.rs](../src/update.rs), the catalog and signature checks are in [src/update/releases.rs](../src/update/releases.rs), and the trusted keys are in [assets/keys/release_keys.json](../assets/keys/release_keys.json). The shared [release specification](releases.md) also describes the previous stable launcher. Its C# source references belong to the stable release tags.

## Release

Forgejo’s release workflow builds nightlies on `main` and stables from approved version tags. It checks both shipped programs before the publish job verifies and signs the release files. Only the restricted deploy job accesses the signing key and publishes. The launcher and Tooling share `assets/keys/release_keys.json` through `scripts/release_keys.json`. The workflow passes `--product launcher` to the pinned Tooling release script.
