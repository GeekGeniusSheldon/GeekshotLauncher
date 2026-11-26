"""Run on an empty X display, e.g. xvfb-run -a python -I tests/test_rust_window.py PATH."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


def exercise(executable, directory, *, upgrading=False):
    root = directory / "launcher"
    root.mkdir()
    settings = root / "settings-v2.json"
    prior = root / "settings.json"
    initial_settings = {"format": 2,
                       "defaultChannel": "stable", "checkUpdates": False, "fixture": 319}
    if upgrading:
        initial_settings.update(relistedLostBuilds=True, keptFolders=[], keptFolderNames=[])
        prior.write_text(json.dumps(initial_settings))
    else:
        settings.write_text(json.dumps(initial_settings))
    slot = Path("save/5a3c9e1f0b7d24680000000000000001/slot_00/progress.sav")
    previous = directory / "data/longshot/user" / slot
    previous.parent.mkdir(parents=True)
    previous.write_bytes(b"synthetic untouched external file")
    if upgrading:
        game = directory / "Games/Longshot/stable"
        mod = game / "mods/Forest/romfs/fixture.bin"
        mod.parent.mkdir(parents=True)
        mod.write_bytes(b"synthetic stable mod")
        entry = {"id": "stable-fixture", "name": "Longshot", "folder": str(game),
                 "version": "v3.2.0", "channel": "stable", "default": True}
        registry = {"format": 1, "home": str(root), "builds": [entry]}
        (root / "builds.json").write_text(json.dumps(registry))
    inherited = {key: value for key, value in os.environ.items()
                 if not key.startswith(("LONGSHOT_", "HOOKSHOT_", "HOS_"))}
    env = dict(inherited, HOME=str(directory), XDG_DATA_HOME=str(directory / "data"),
               XDG_CACHE_HOME=str(directory / "cache"), LONGSHOT_LAUNCHER_HOME=str(root),
               SLINT_BACKEND="winit-software", LONGSHOT_LAUNCHER_NO_PREFETCH="1", APPIMAGE_EXTRACT_AND_RUN="1")
    env.pop("WAYLAND_DISPLAY", None)
    headless = env.copy()
    headless.pop("DISPLAY", None)
    check = subprocess.run([executable, "--self-check"], capture_output=True, text=True,
                           env=headless, check=True, timeout=30)
    assert check.stdout.strip().startswith("LongshotLauncher "), check.stdout

    def windows():
        result = subprocess.run(["xdotool", "search", "--onlyvisible", "--name", "^Longshot Launcher$"],
                                env=env, capture_output=True, text=True, check=False)
        if result.returncode not in (0, 1):
            raise RuntimeError(result.stderr)
        return result.stdout.splitlines()

    def x(*args):
        return subprocess.check_output(["xdotool", *args], env=env, text=True)

    with subprocess.Popen([executable], env=env, cwd=directory) as app:
        try:
            deadline = time.monotonic() + 30
            while not (visible := windows()):
                if app.poll() is not None or time.monotonic() >= deadline:
                    raise RuntimeError(f"Window did not appear. Process status {app.poll()}")
                time.sleep(0.1)
            assert len(visible) == 1, visible
            window = visible[0]
            subprocess.run([executable], env=env, cwd=directory, check=True, timeout=30)
            # Wait until the first instance has processed the second one's focus request.
            deadline = time.monotonic() + 15
            while (root / "launcher.show").exists():
                if time.monotonic() >= deadline:
                    raise RuntimeError("The first launcher did not handle the second launch")
                time.sleep(0.05)
            assert windows() == [window], "A second launch must reuse the open window"
            x("windowmove", window, "0", "0")
            x("windowfocus", "--sync", window)
            x("key", "Escape")
            deadline = time.monotonic() + 5
            while not json.loads(settings.read_text()).get("setupVisited"):
                if time.monotonic() >= deadline:
                    raise RuntimeError("Leaving first-run setup did not return to the launcher")
                time.sleep(0.05)
            assert (root / "profiles/default").is_dir()
            assert json.loads(settings.read_text())["fixture"] == 319
            assert previous.read_bytes() == b"synthetic untouched external file"
            migrated = root / "profiles/default/saves" / slot
            if upgrading:
                assert json.loads(prior.read_text()) == initial_settings
                assert migrated.read_bytes() == previous.read_bytes()
                copies = list((root / "profiles/default/mods").rglob("fixture.bin"))
                assert len(copies) == 1 and copies[0].read_bytes() == b"synthetic stable mod"
                assert mod.read_bytes() == b"synthetic stable mod"
            else:
                assert not prior.exists()
                assert not migrated.exists()

            geometry = dict(line.split("=", 1) for line in
                            x("getwindowgeometry", "--shell", window).splitlines())
            width = int(geometry["WIDTH"])
            height = int(geometry["HEIGHT"])
            assert width >= 960 and height >= 560, geometry
            display_width, _ = map(int, x("getdisplaygeometry").split())
            if display_width < width:
                # A small Xvfb screen can be narrower than the minimum window.
                # Bring its title-bar controls onto the display before clicking.
                x("windowmove", "--sync", window, str(display_width - width), "0")
            x("mousemove", "--window", window, str(width - 32), "32", "click", "1")
            assert app.wait(timeout=15) == 0
        finally:
            if app.poll() is None:
                app.kill()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="longshot-ui-") as temporary:
        exercise(Path(sys.argv[1]).resolve(strict=True), Path(temporary))
    with tempfile.TemporaryDirectory(prefix="longshot-stable-upgrade-") as temporary:
        exercise(Path(sys.argv[1]).resolve(strict=True), Path(temporary), upgrading=True)
    print("Verified stable mods and saves migrate on upgrade and external saves stay untouched on a fresh install.")
    print("Passed headless self-check, native window, single instance, first-run navigation, profile initialization, untouched external data and close.")
