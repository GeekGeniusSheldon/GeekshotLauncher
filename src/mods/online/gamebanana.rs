use super::{
    Details, Download, Entry, Listing, OnlineInstall, agent, install_choice, is_https, preview,
    words,
};
use anyhow::{Context, Result, ensure};
use html5gum::{Token, Tokenizer};
use serde::Deserialize;
use std::{collections::HashMap, time::Duration};
use url::Url;

const HOST: &str = "gamebanana.com";
const GAME_ID: u64 = 26242;
const PAGE_SIZE: usize = 15;
const ITEM_API: &str = "https://api.gamebanana.com/Core/Item/Data";

pub(super) fn page_url(id: u64) -> String {
    format!("https://{HOST}/mods/{id}")
}

pub(super) fn browse(query: &str, page: u32) -> Result<Listing> {
    let path = if query.is_empty() {
        format!("Game/{GAME_ID}/Subfeed")
    } else {
        "Util/Search/Results".to_owned()
    };
    let mut url = api_url(&path);
    url.query_pairs_mut()
        .append_pair("_sModelName", "Mod")
        .append_pair("_nPerpage", &PAGE_SIZE.to_string())
        .append_pair("_nPage", &page.to_string());
    if !query.is_empty() {
        url.query_pairs_mut()
            .append_pair("_idGameRow", &GAME_ID.to_string())
            .append_pair("_sSearchString", query);
    }
    let Some(listing) = json::<Feed>(&url, Duration::from_secs(20))? else {
        return Ok(Listing::default());
    };
    let mods = listing
        .mods
        .into_iter()
        .filter(|entry| {
            entry.kind == "Mod"
                && (!query.is_empty() || !mature(entry.rated, entry.visibility.as_deref()))
                && entry
                    .game
                    .as_ref()
                    .map_or(query.is_empty(), |game| game.id == GAME_ID)
        })
        .take(PAGE_SIZE)
        .collect::<Vec<_>>();
    let mut files = file_choices(&mods);
    Ok(Listing {
        has_next: !listing.meta.complete,
        mods: mods
            .into_iter()
            .map(|entry| Entry {
                id: entry.id,
                name: words::clean(&entry.name),
                author: entry
                    .author
                    .map_or_else(String::new, |author| words::clean(&author.name)),
                version: words::clean(entry.version.as_deref().unwrap_or_default()),
                install: files.remove(&entry.id).unwrap_or(OnlineInstall::Unknown),
                preview: entry.preview.and_then(|media| media.first()),
            })
            .collect(),
    })
}

/// The feed omits file counts. Fetch them together so browsing does not load every mod's profile.
fn file_choices(mods: &[Submission]) -> HashMap<u64, OnlineInstall> {
    if mods.is_empty() {
        return HashMap::new();
    }
    let mut url = Url::parse(ITEM_API).expect("fixed GameBanana item URL");
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("return_keys", "1")
            .append_pair("format", "json_min");
        for entry in mods {
            query
                .append_pair("itemtype[]", "Mod")
                .append_pair("itemid[]", &entry.id.to_string())
                .append_pair("fields[]", "Url().sProfileUrl(),Files().aFiles()");
        }
    }
    // The profile still has the exact file list if the batch request fails.
    json::<Vec<serde_json::Value>>(&url, Duration::from_secs(4))
        .ok()
        .flatten()
        .into_iter()
        .flatten()
        .filter_map(|row| serde_json::from_value::<FileListing>(row).ok()?.choice())
        .collect()
}

#[derive(Deserialize)]
struct FileListing {
    #[serde(rename = "Url().sProfileUrl()")]
    page: Option<String>,
    #[serde(rename = "Files().aFiles()")]
    files: Option<FileList>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum FileList {
    ById(HashMap<String, ReleaseFile>),
    Array(Vec<ReleaseFile>),
}

impl FileListing {
    fn choice(self) -> Option<(u64, OnlineInstall)> {
        let id = self
            .page?
            .strip_prefix("https://gamebanana.com/mods/")?
            .parse()
            .ok()?;
        let files = match self.files? {
            FileList::ById(files) => files.into_values().collect(),
            FileList::Array(files) => files,
        };
        Some((
            id,
            install_choice(
                files
                    .iter()
                    .filter(|file| !file.archived)
                    .map(|file| (file.name.as_str(), file.size)),
            ),
        ))
    }
}

fn plain_description(html: &str) -> String {
    let mut text = String::new();
    let mut hidden = None;
    for token in Tokenizer::new(html).flatten() {
        match token {
            Token::StartTag(tag) if hidden.is_none() => match tag.name.as_ref() {
                b"script" | b"style" | b"template" | b"iframe" | b"svg" if !tag.self_closing => {
                    hidden = Some(tag.name)
                }
                name if paragraph_boundary(name) => text.push('\n'),
                _ => {}
            },
            Token::EndTag(tag) => {
                if hidden.as_ref() == Some(&tag.name) {
                    hidden = None;
                } else if hidden.is_none() && paragraph_boundary(tag.name.as_ref()) {
                    text.push('\n');
                }
            }
            Token::String(run) if hidden.is_none() => {
                text.extend(String::from_utf8_lossy(&run).chars().map(|character| {
                    if character.is_whitespace() {
                        ' '
                    } else {
                        character
                    }
                }));
            }
            _ => {}
        }
    }
    words::clean_text(&text)
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn paragraph_boundary(name: &[u8]) -> bool {
    matches!(
        name,
        b"p" | b"br"
            | b"div"
            | b"li"
            | b"hr"
            | b"blockquote"
            | b"td"
            | b"th"
            | b"h1"
            | b"h2"
            | b"h3"
            | b"h4"
            | b"h5"
            | b"h6"
    )
}

pub(super) fn details(id: u64) -> Result<Details> {
    let details = json::<Profile>(
        &api_url(&format!("Mod/{id}/ProfilePage")),
        Duration::from_secs(20),
    )?
    .context("GameBanana no longer lists this mod.")?;
    ensure!(
        details.id == id && details.game.id == GAME_ID,
        "This listing is for a different game."
    );
    Ok(Details {
        name: words::clean(&details.name),
        author: details
            .author
            .map_or_else(String::new, |author| words::clean(&author.name)),
        version: words::clean(details.version.as_deref().unwrap_or_default()),
        category: details
            .category
            .map_or_else(String::new, |category| words::clean(&category.name)),
        description: plain_description(details.description.as_deref().unwrap_or_default()),
        licence: plain_description(details.licence.as_deref().unwrap_or_default()),
        files: details
            .files
            .into_iter()
            .filter(|file| !file.archived)
            .map(|file| Download {
                url: Url::parse(&format!("https://{HOST}/dl/{}", file.id))
                    .expect("fixed GameBanana download URL"),
                id: file.id,
                name: file.name,
                size: file.size,
                description: file.description,
                version: file.version,
            })
            .collect(),
    })
}

/// GameBanana flags mature mods with content ratings and a visibility other than `show`.
fn mature(rated: bool, visibility: Option<&str>) -> bool {
    rated || visibility.is_some_and(|v| v != "show")
}

fn api_url(path: &str) -> Url {
    Url::parse(&format!("https://{HOST}/apiv11/{path}")).expect("fixed GameBanana API URL")
}

pub(super) fn allowed(url: &Url, files: bool) -> bool {
    is_https(url)
        && match url.host_str() {
            Some(HOST) => true,
            Some("files.gamebanana.com") => files,
            Some(host) if files => host
                .strip_prefix("filecache")
                .and_then(|host| host.strip_suffix(".gamebanana.com"))
                .is_some_and(|number| {
                    !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
                }),
            _ => false,
        }
}

fn json<T: serde::de::DeserializeOwned>(url: &Url, timeout: Duration) -> Result<Option<T>> {
    ensure!(
        allowed(url, false)
            || (is_https(url)
                && url.host_str() == Some("api.gamebanana.com")
                && url.path() == "/Core/Item/Data"),
        "This URL is outside the GameBanana catalog."
    );
    let mut reply = agent(timeout)
        .get(url.as_str())
        .header("Accept", "application/json")
        .call()
        .context("Could not reach GameBanana")?;
    ensure!(
        reply.status() == 200,
        "GameBanana could not load the catalog (HTTP {}).",
        reply.status().as_u16()
    );
    let bytes = reply
        .body_mut()
        .with_config()
        .limit(4 << 20)
        .read_to_vec()?;
    parse_response(&bytes)
}

fn parse_response<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<Option<T>> {
    // The search endpoint sends an empty 200 response when there are no matches.
    if bytes.is_empty() {
        return Ok(None);
    }
    serde_json::from_slice(bytes)
        .map(Some)
        .context("GameBanana returned an unreadable catalog response")
}

#[derive(Deserialize)]
struct Game {
    #[serde(rename = "_idRow")]
    id: u64,
}

#[derive(Deserialize)]
struct Feed {
    #[serde(rename = "_aRecords")]
    mods: Vec<Submission>,
    #[serde(rename = "_aMetadata")]
    meta: Metadata,
}

#[derive(Deserialize)]
struct Metadata {
    #[serde(rename = "_bIsComplete")]
    complete: bool,
}

#[derive(Deserialize)]
struct Submission {
    #[serde(rename = "_idRow")]
    id: u64,
    #[serde(rename = "_sName")]
    name: String,
    #[serde(rename = "_sModelName")]
    kind: String,
    #[serde(rename = "_aGame")]
    game: Option<Game>,
    /// GameBanana flags mature content here. Such mods stay out of the browse list but can be searched for.
    #[serde(rename = "_bHasContentRatings", default)]
    rated: bool,
    #[serde(rename = "_sInitialVisibility")]
    visibility: Option<String>,
    #[serde(rename = "_aSubmitter")]
    author: Option<Named>,
    #[serde(rename = "_sVersion")]
    version: Option<String>,
    #[serde(rename = "_aPreviewMedia")]
    preview: Option<preview::Media>,
}

#[derive(Deserialize)]
struct Named {
    #[serde(rename = "_sName")]
    name: String,
}

#[derive(Deserialize)]
struct Profile {
    #[serde(rename = "_idRow")]
    id: u64,
    #[serde(rename = "_sName")]
    name: String,
    #[serde(rename = "_aGame")]
    game: Game,
    #[serde(default, rename = "_aFiles")]
    files: Vec<ReleaseFile>,
    #[serde(rename = "_aSubmitter")]
    author: Option<Named>,
    #[serde(rename = "_sVersion")]
    version: Option<String>,
    #[serde(rename = "_aCategory")]
    category: Option<Named>,
    #[serde(rename = "_sText")]
    description: Option<String>,
    #[serde(rename = "_sLicense")]
    licence: Option<String>,
}

#[derive(Deserialize)]
struct ReleaseFile {
    #[serde(rename = "_idRow")]
    id: u64,
    #[serde(rename = "_sFile")]
    name: String,
    #[serde(rename = "_nFilesize")]
    size: u64,
    #[serde(rename = "_sDescription")]
    description: Option<String>,
    #[serde(rename = "_sVersion")]
    version: Option<String>,
    #[serde(default, rename = "_bIsArchived")]
    archived: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mature_mods_are_recognised() {
        assert!(mature(true, Some("hide")));
        assert!(mature(true, None));
        assert!(mature(false, Some("warn")));
        assert!(!mature(false, Some("show")));
        assert!(!mature(false, None));
    }

    #[test]
    fn a_search_with_no_results_is_an_empty_page() -> Result<()> {
        assert!(parse_response::<Feed>(b"")?.is_none());
        assert!(parse_response::<Feed>(b"<html>").is_err());
        Ok(())
    }

    #[test]
    fn a_discovery_action_counts_only_current_files() -> Result<()> {
        let mut item: serde_json::Value = serde_json::from_str(
            r#"{"Url().sProfileUrl()": "https://gamebanana.com/mods/123", "Files().aFiles()": {
                "4": {"_idRow": 4, "_sFile": "current.zip", "_nFilesize": 100},
                "5": {"_idRow": 5, "_sFile": "old.zip", "_nFilesize": 100, "_bIsArchived": true}
            }}"#,
        )?;
        let choice = |value| serde_json::from_value::<FileListing>(value).ok()?.choice();
        assert_eq!(choice(item.clone()), Some((123, OnlineInstall::Single)));
        item["Files().aFiles()"]["5"]["_bIsArchived"] = false.into();
        assert_eq!(choice(item.clone()), Some((123, OnlineInstall::Multiple)));
        item["Files().aFiles()"] = serde_json::json!([]);
        assert_eq!(choice(item.clone()), Some((123, OnlineInstall::None)));
        item["Files().aFiles()"] =
            serde_json::json!([{"_idRow": 4, "_sFile": "current.rar", "_nFilesize": 100}]);
        assert_eq!(choice(item.clone()), Some((123, OnlineInstall::Single)));
        item["Files().aFiles()"][0]["_sFile"] = "current.7z".into();
        assert_eq!(choice(item.clone()), Some((123, OnlineInstall::Single)));
        item["Files().aFiles()"][0]["_sFile"] = "current.tar".into();
        assert_eq!(
            choice(item.clone()),
            Some((123, OnlineInstall::Unsupported))
        );
        item["Url().sProfileUrl()"] = "https://example.com/mods/123".into();
        assert_eq!(choice(item), None);
        Ok(())
    }

    #[test]
    fn profile_descriptions_keep_paragraphs_and_render_as_plain_text() {
        assert_eq!(
            plain_description(
                "<h2>Changes</h2>\n<p>New <b>models</b> &amp; textures.<br>Choose a version.</p><script>hidden</script>"
            ),
            "Changes\n\nNew models & textures.\n\nChoose a version."
        );
    }
}
