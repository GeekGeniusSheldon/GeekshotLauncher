using System.Text.Json.Nodes;
using LongshotLauncher.Core;

/// The nightly launcher's versions in builds.json (BuildRegistry.NightlyRow): both launchers shared the file before the nightly
/// kept its own list, so this one found longshot-builder's versions there and listed them as installed, with Play. They are not
/// listed here now, and every save writes them back exactly as they were. No game, no network
static partial class Program
{
    static void NightlyRowChecks()
    {
        var p = Platforms.Current;
        var home = Folder("nightly-rows-home");
        var games = Folder("nightly-rows-games");
        var old = Path.Combine(games, "stable", "v3.0.0");
        Game(old, "v3.0.0");
        var inVersions = Path.Combine(home, "versions", "nightly-500-aaaaaaaa", "builds", "default");
        Game(inVersions, "nightly-500-aaaaaaaa");
        var recorded = Path.Combine(games, "nightly", "nightly-501-bbbbbbbb");
        Game(recorded, "nightly-501-bbbbbbbb");
        File.WriteAllText(Path.Combine(recorded, NeedsNightlyLauncher.BuildRecord), "{}");
        var marked = Path.Combine(games, "marked");
        // (the nightly's rows as it writes them: fields this launcher does not know, nupInPlace among them, and the default)
        var path = Path.Combine(home, "builds.json");
        File.WriteAllText(path, new JsonObject
        {
            ["format"] = 1,
            ["builds"] = new JsonArray(
                new JsonObject { ["id"] = "s1", ["folder"] = old, ["version"] = "v3.0.0", ["channel"] = "stable" },
                new JsonObject { ["id"] = "n1", ["folder"] = inVersions, ["version"] = "nightly-500-aaaaaaaa", ["channel"] = "nightly", ["default"] = true,
                                 ["profileHint"] = "kept" },
                new JsonObject { ["id"] = "n2", ["folder"] = recorded, ["version"] = "nightly-501-bbbbbbbb", ["channel"] = "nightly" },
                new JsonObject { ["id"] = "n3", ["folder"] = marked, ["version"] = "nightly-502-cccccccc", ["channel"] = "nightly", ["nupInPlace"] = true }),
        }.ToJsonString());

        var reg = BuildRegistry.Load(path);
        Require(reg.Builds.Select(b => b.Id).SequenceEqual(["s1"]) && reg.Default?.Id == "s1",
                "Only this launcher's version is listed: not the nightly's (a version folder, longshot-builder's record, nupInPlace), and the default is this list's.");
        Require(reg.NightlyFolders.SequenceEqual([inVersions, recorded, marked])
                && reg.NightlyVersions.SequenceEqual(["nightly-500-aaaaaaaa", "nightly-501-bbbbbbbb", "nightly-502-cccccccc"]),
                "The nightly's folders and versions are known, to be left alone.");

        // (a change here, saved: the nightly's rows come back whole, fields this launcher doesn't know included, not its default)
        reg.Add(Path.Combine(games, "stable", "v3.1.0"), "v3.1.0", Versions.Stable);
        reg.Save();
        var saved = (JsonArray)JsonNode.Parse(File.ReadAllText(path))!["builds"]!;
        JsonObject Row(string id) => saved.OfType<JsonObject>().Single(r => r["id"]!.GetValue<string>() == id);
        Require(saved.Count == 5 && Row("n1")["profileHint"]!.GetValue<string>() == "kept" && Row("n3")["nupInPlace"]!.GetValue<bool>()
                && Row("n1")["default"]!.GetValue<bool>() == false && Row("s1")["default"]!.GetValue<bool>(),
                "Saved, the nightly's rows are written back as they were (nupInPlace and fields unknown here kept), never this list's default.");
        var again = BuildRegistry.Load(path);
        Require(again.Builds.Count == 2 && again.NightlyFolders.Count == 3, "Loaded again: the same split.");

        // (a game folder longshot-builder built, in the builds folder with no row: never listed again here)
        var buildsFolder = Folder("nightly-rows-builds");
        var lost = Path.Combine(buildsFolder, "nightly", "nightly-503-dddddddd");
        Game(lost, "nightly-503-dddddddd");
        File.WriteAllText(Path.Combine(lost, NeedsNightlyLauncher.BuildRecord), "{}");
        var plain = Path.Combine(buildsFolder, "stable", "v3.2.0");
        Game(plain, "v3.2.0");
        var relist = BuildRegistry.Load(Path.Combine(Folder("nightly-rows-relist"), "builds.json"));
        var relisted = Leftovers.Relist(relist, buildsFolder, p);
        Require(relisted.Select(b => b.Folder).SequenceEqual([plain]), "Relist takes make_game.py's game back, never longshot-builder's.");
    }
}
