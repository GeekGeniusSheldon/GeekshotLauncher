# Pull request builds

Open Versions and add a version to select a Longshot pull request. The launcher fetches the current signed nightly builder, asks it to compile the selected revision with `from-source`, and builds the game locally. Builds from main and pull requests have their own folders.

## Older processors

Longshot's prebuilt versions (stable, nightly and earlier releases) are built for x86-64-v3: they need AVX2, FMA,
BMI1, BMI2, MOVBE, LZCNT and F16C, and an OS that enables AVX. The launcher reads these with `cpuid` at start-up
(`src/cpu.rs`); the launcher itself is built for plain x86-64, so it runs on any PC. On a processor without them, Add
version offers only the main branch and pull requests, and the first start says so once (remembered as
`oldCpuNoticeSeen` in the launcher's settings). A build from source compiles everything on the PC for its own
processor (`-march=native`): the nightly builder that starts it is built for plain x86-64, and the builder it compiles
builds the game natively. The first build takes longer, and main and pull requests are not tested releases. A release
build on such a processor stops with the builder's `cpu_too_old` error. `LONGSHOT_LAUNCHER_FAKE_OLD_CPU=1` makes the
launcher act as if the processor had no AVX2, FMA or BMI2.

Type a pull request's number or link, or pick one from the list under it. The launcher looks the number up once you stop typing for a moment, or at once when you press Enter or leave the box. The list then shows that pull request, or says why it can't be built: merged, closed, no such pull request, or open but not listed for building yet.

Review the author, revision and warnings before confirming. Source builds run contributor code with your account’s permissions. For unreviewed code the launcher asks you to confirm the pull request number. A new head commit must be reviewed again.

Export any saves you want to keep separately from the active profile before trying a development build. Use Versions to switch back to an installed release.
