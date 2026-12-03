# How the launcher calls the builder

Each version folder holds a Longshot builder (`Longshot.exe` or `Longshot.x86_64`). The launcher speaks its command line,
**protocol 2** (Longshot's `docs/dev/reference/build.md`, "Protocol"). Every builder command is made in one place,
`src/game/builder_cli.rs` (`invoke`). No other code adds a builder argument.

## The rule for every command

- **Places in the environment.** `LONGSHOT_CACHE` (the builder files under the cache chosen in Settings),
  `LONGSHOT_STORE` (its `store/`), `LONGSHOT_SHADER_STORE` and `LONGSHOT_BUILDER_EXE` (the launcher, which
  `longshot_version.txt` names). No `--cache`, `--store`, `--work`, `--root`, `--profile-id`, `--no-self-update` or
  `--builder-exe` flag.
- **The profile is a folder**: `--profile <data>/profiles/<id>`. The builder reads and writes its `profile.json`.
- **`--output json`**: the builder shows no window of its own. The launcher reads its events and shows them. The one
  exception is a shortcut's play (below), `--output user`.

| Kind | Command | Used by |
| --- | --- | --- |
| Check | `check --game <file>` | Setup's first screen: the file check |
| Build | `build --profile <dir> --game <file> --language <code> --upscaler <list> [--accept-licenses <vendors>] --prepare-shaders on\|off --jobs N [--streamline on\|off] [--send-build-statistics]` | A new version, a rebuild, an update. The build prepares the shaders itself |
| Play | `play --profile <dir> [--send-build-statistics]`, `--output json` from the window, `--output user` from a shortcut | Every **Play**: Home, Versions, desktop and Steam shortcuts |
| Info | `info --profile <dir>` | The version's protocol and capabilities, its game folder for the profile and whether play finds it current |
| Fetch | `fetch <tag> --out <folder> [--from <folder> ...]` | Installing or updating a version's builder |
| From source | `from-source --self --archive <file> --commit <sha> --out <folder> --name <version>` | A pull request's or main's version, by the builder compiled from that commit |
| Verify | `verify --out <folder>` | Reusing an existing build for a new version |
| Extract RomFS | `extract-romfs --game <file> --out <folder>` | Settings' RomFS export |
| Perf report | `perf-report <game folder> --send` | Sending the previous session's statistics before a play |
| Mod | `mod --profile <dir> <command> ...` | The Mods tab. `LONGSHOT_CACHE` names the mod store's cache |

A pull request's or main's version gets its builder by `from-source`: the launcher compiles that commit's own builder
first ([pull request builds](pull-requests.md#what-happens-step-by-step)), asks its `info` for protocol 2, and calls
`from-source --self` on it, which makes the version folder of that builder (the one command `invoke` makes for a builder it
built itself). A commit too old for that is refused, saying so. The finished version folder is called with the commands above like any other.

## Old builders

The launcher asks a version's builder for `info` once (remembered until the program changes) and reads its `protocol`.
A builder that says none, or another number, is never called with these flags: Play, a rebuild and the Mods tab stop
with "This version was made for an older launcher. Choose Update on the Versions page to play it.", and the Versions
list shows the version as **Needs an update** once it has been asked. Updating fetches a builder of protocol 2 into the
same folder. A newer protocol asks to update the launcher instead.

## Play

Play is the same command everywhere; only its `--output` differs.

- **From the launcher's window**: `--output json`. The Launch page shows the builder's progress events, with Stop, when
  it rebuilds or prepares shaders. Steam opens the game instead, for a version with a Steam tile, only when `info` says
  nothing needs building first.
- **From a shortcut** (`--play`, what Steam tiles and desktop shortcuts run): the launcher stays out of sight and the
  builder shows its own windows (`--output user`): its progress window for a rebuild and for a shader preparation alone
  (play's `ensure_built` runs both through the builder's progress window; the game's own start-up screen is used only
  with `--output json`), and its message box when the play fails (exit status 120, 121 or 123: the launcher then shows
  no second dialog). On Windows the builder is a windowed program started with no console window.

The version's upscalers are written into the profile's `upscalers` before play (play takes no `--upscaler`), and the
licences the player accepted into its `licenses`, so each version plays with the modules chosen for it.

## Streamline

Frame Generation through NVIDIA Streamline is a choice inside a version's DLSS module, kept in the version's record
beside its modules, not an upscaler. The builder reads it from the profile: `"streamline": true` in `profile.json`
(the key is taken out when off), together with the receipt `licenses.streamline` at Streamline's pin, which only the
launcher writes (`--accept-licenses` never carries it). Only a builder whose `info` lists `streamline` in
`capabilities.builder` is told of it (the capabilities are remembered with the protocol):

- **Build**: `--streamline on|off`, after writing the receipt for `on`. The builder writes the choice into the profile.
- **Play**: play takes no `--streamline`, so the launcher writes the version's choice and the receipt into the profile
  before it, as for the upscalers.

A builder without the capability is told nothing and its profile key is left as it is; the Versions page greys the
choice out and says so.

## Steam tiles

**Settings → Add Longshot Launcher to Steam** adds or removes one tile, "Longshot Launcher", that opens the launcher
normally (no `--play`), with the launcher's Steam artwork. The checkbox shows whether that tile is in the signed-in
account's library. A tile for a moved launcher is written again for its new place.


The launcher writes Steam's `shortcuts.vdf` itself (no builder command). Each tile starts the launcher,
`--play <version> --profile <folder> --launcher-home <folder>`, and keeps its Steam id when it changes. Tiles an
earlier launcher pointed at a builder are moved to the launcher when the launcher next writes or checks its shortcuts
(each time its window opens), keeping their id, art, controller layout and play time.
