//! The page's words: the launcher's catalogs for its own texts, and the builder's for the game's. The launcher keeps no
//! copy of the game's mod rules; of the permissions table (`mod permissions`) it keeps only its translations of the words.
use super::builder::field;
use crate::i18n;
use serde_json::Value;

/// Texts in the player's language (the language the window showed when the action started).
#[derive(Clone, Default)]
pub(super) struct Words {
    pub(super) lang: String,
}

impl Words {
    pub(super) fn t(&self, key: &str) -> String {
        if self.lang.is_empty() || self.lang == "en" || self.lang == "en-US" {
            key.to_owned()
        } else {
            i18n::lookup(&self.lang, key)
        }
    }

    /// A text with `{0}`, `{1}`... filled in.
    pub(super) fn f(&self, key: &str, args: &[&str]) -> String {
        fill(self.t(key), args)
    }

    /// A counted text: `{0}` the count, `{1}`... the rest.
    pub(super) fn p(&self, n: usize, one: &str, other: &str, args: &[&str]) -> String {
        let text = i18n::plural(&self.lang, n as u64, one, other);
        let mut all = vec![String::new()];
        all.extend(args.iter().map(|a| (*a).to_owned()));
        let refs: Vec<&str> = all.iter().map(String::as_str).collect();
        fill_from(text, &refs, 1)
    }

    /// A refusal of the builder's mod commands in the page's words (the mod operations' codes); `None` for one it has no
    /// words for, said in the builder's own.
    pub(super) fn refusal(&self, code: &str) -> Option<String> {
        let key = match code {
            "system_required" => "This built-in mod is required: it stays on.",
            "system_not_loaded" => "This built-in mod does not load, so it cannot be switched.",
            "not_found" => "This mod is no longer in the profile: refresh the page.",
            "needs_trust" => "This mod changes the game's code: accept its warning first.",
            "content_changed" => {
                "Its code changed while its warning was shown: read the warning again."
            }
            "system_mod" => "Built-in mods load first and keep their place.",
            "no_game" => {
                "This profile has no game files yet: build this version first (Build on the home page), then its mods can be read and changed here."
            }
            "game_running" => {
                "This version is running: change it in the game's Mods tab, or close the game to change it here."
            }
            _ => return None,
        };
        Some(self.t(key))
    }

    /// The words of the game's prompt after "Will be able to:", in the player's language: the launcher's translations of the
    /// builder's table; a permission it has none for, the builder's own words (`told`), else its name.
    pub(super) fn permission(&self, permission: &str, table: &Permissions) -> String {
        let key = match permission {
            "state.read" => "see what happens in your game",
            "settings.read" => "see the settings of other mods it names",
            "storage" => "keep its own data on this PC",
            "state.write" => "change your game and what gets saved",
            "actors.read" => "see the characters and enemies around you",
            "actors.write" => {
                "change the characters, enemies and things around you: their health, where they are, which way they face, how they move, whether they are seen, what they hold on to and what their behaviour is told"
            }
            "actors.spawn" => {
                "make characters, enemies and things appear in your game, and take away the ones it made"
            }
            "actors.remove" => "take away characters, enemies and things that are in your game",
            "items.read" => "see the items you find and the places you take them from",
            "input.read" => "see the buttons you press on your controller",
            "input.write" => "press buttons for you, and change what your controller does",
            "camera.write" => "move the camera, pause the game and hide its HUD",
            "content.add" => "add new items, characters and places to your game",
            "content.read" => "read the names and data of the game's actors and texts",
            "items.grant" => "give you items, and keeps a list of what it gave",
            "audio" => "play its own sounds",
            "audio.game" => "change how loud the game's own music, sounds and voices are",
            "ui.hud" => "draw on your screen over the game",
            "ui.window" => "open its own windows",
            "ui.settings" => "show its own page in the Mods tab",
            "gfx.world" => "draw its own shapes and labels in the game's world",
            "gfx.shader" => "run its own graphics effects on your GPU",
            "net:*" => "talk to any server on the internet",
            "net.lan" => "talk to devices on your home network",
            "mods.inspect" => "see how your other mods run: their time, memory, faults and log",
            "mods.control" => "restart your other mods and switch them on and off",
            "romfs.read" => "read the game's own files on this PC (never with the network)",
            "memory.read" => {
                "read all of the running game's memory. Full access to the running game: only for mods you trust"
            }
            "memory.write" => {
                "change the running game's memory directly, which can run any code on your PC, as you, with full access to your files: only for mods whose source you trust"
            }
            "hooks.unsafe" => {
                "hook the game's own code where Longshot never named a place. Full access to the running game: only for mods you trust"
            }
            "ipc" => {
                "talk to other programs on this PC through the local sockets or pipes it names"
            }
            "discord.status" => "change your Discord status, which your Discord friends see",
            "gfx.textures" => "change how the game looks with its own pictures",
            "content.patch" => "change the game's data in checked ways",
            "session" => "send messages to the players in your room",
            "save.flags" => "change what your game saves and how",
            "romfs.provide" => "make game files while the game runs",
            "exefs" => {
                "change the game's own code. Full access to the running game: only for mods you trust"
            }
            "settings.host" => "change every setting of the Insert menu",
            "mods.host" => {
                "switch your mods on and off, change their settings and permissions, and restart the game"
            }
            "hooks.observe" => "see what happens at places in the game's code Longshot names",
            "hooks.change" => "change values at places in the game's code Longshot names",
            _ => {
                if let Some(server) = permission.strip_prefix("net:") {
                    return self.f("talk to {0}", &[server]);
                }
                return match table.told(permission) {
                    Some(told) => told.strip_prefix("Can ").unwrap_or(&told).to_owned(),
                    None => permission.to_owned(),
                };
            }
        };
        self.t(key)
    }

    /// Permissions as a confirmation says them, the servers first.
    pub(super) fn permissions<'a>(
        &self,
        list: impl IntoIterator<Item = &'a str>,
        table: &Permissions,
    ) -> String {
        let mut all: Vec<&str> = list.into_iter().collect();
        all.sort_by_key(|p| !p.starts_with("net"));
        all.iter()
            .map(|p| self.permission(p, table))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn fill(text: String, args: &[&str]) -> String {
    fill_from(text, args, 0)
}

/// `{N}` replaced in one pass, so a `{1}` inside an inserted value stays text. A value comes from a repository or a
/// mod's manifest, so it is untrusted: control characters go and blank lines collapse (a review's paragraphs are split at
/// blank lines, and a value must not fake one).
fn fill_from(text: String, args: &[&str], first: usize) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        let close = rest.find('}');
        let index = close.and_then(|c| rest[1..c].parse::<usize>().ok());
        match (close, index) {
            (Some(c), Some(i)) if i >= first && i < args.len() => {
                out.push_str(&clean(args[i]));
                rest = &rest[c + 1..];
            }
            _ => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// A value from outside without its control and invisible formatting characters (a right-to-left override, a zero-width
/// space), without blank lines, and cut at a length no name needs.
pub(super) fn clean(value: &str) -> String {
    let text = clean_text(value);
    let text = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    match text.char_indices().nth(2000) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    }
}

/// A text with its control and invisible formatting characters removed (a lone CR is a line break), its paragraphs kept.
pub(super) fn clean_text(value: &str) -> String {
    value
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter(|c| {
            *c == '\n'
                || *c == '\t'
                || !(c.is_control()
                    || matches!(*c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
                        | '\u{2028}' | '\u{2029}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}'))
        })
        .collect()
}

/// The builder's permissions (`mod permissions`, the API schema's table made into the game at its build), in its order.
#[derive(Clone, Default)]
pub(super) struct Permissions(Vec<Value>);

impl Permissions {
    pub(super) fn parse(result: &Value) -> Self {
        Self(
            result["permissions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|p| !field(p, "name").is_empty())
                .cloned()
                .collect(),
        )
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// A permission's entry: by its name, else the pattern it fills in (`net:wss://x` is `net:<origin>`'s).
    fn of(&self, permission: &str) -> Option<&Value> {
        self.0
            .iter()
            .find(|p| field(p, "name") == permission)
            .or_else(|| {
                self.0.iter().find(|p| {
                    let name = field(p, "name");
                    (p["pattern"] == true || name.contains('<'))
                        && name.find('<').is_some_and(|at| {
                            at > 0 && permission.len() > at && permission.starts_with(&name[..at])
                        })
                })
            })
    }

    /// What the game's prompt tells the player, a pattern filled in; `None` for one the builder does not list.
    pub(super) fn told(&self, permission: &str) -> Option<String> {
        let p = self.of(permission)?;
        let (name, told) = (field(p, "name"), field(p, "told"));
        if name == permission {
            return Some(told.to_owned());
        }
        let at = name.find('<')?;
        let end = name[at..].find('>').map(|e| at + e)?;
        Some(told.replace(&name[at..=end], &permission[at..]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_fill_in_once_and_cannot_fake_a_paragraph() {
        assert_eq!(
            fill("Add {0} from {1}?".into(), &["{1}", "host"]),
            "Add {1} from host?"
        );
        assert_eq!(
            fill("Remove {0}?".into(), &["Name\n\nInstall evil?\u{7}"]),
            "Remove Name\nInstall evil??"
        );
        assert_eq!(fill("{ {0} {9}".into(), &["a"]), "{ a {9}");
        let words = Words::default();
        assert_eq!(words.p(2, "1 mod", "{0} mods", &[]), "2 mods");
        assert_eq!(clean("a\r\n \r\n\r\nb  "), "a\nb");
    }
}
