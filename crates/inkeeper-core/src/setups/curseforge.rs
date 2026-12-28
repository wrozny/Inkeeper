//! Modpacks and mods of CurseForge. Every question needs the API key of the user, and so does every
//! download.

use super::versions::{Kind, Remote, Version};
use crate::web::{self, Failure};
use serde::Deserialize;
use serde_json::json;
use std::collections::{HashMap, HashSet};

const API: &str = "https://api.curseforge.com/v1";
const MINECRAFT: u32 = 432;

#[derive(Clone, Copy, PartialEq)]
pub enum Class {
    Mod = 6,
    Modpack = 4471,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    class_id: Option<u32>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct File {
    pub id: u32,
    pub mod_id: u32,
    #[serde(default)]
    pub display_name: String,
    pub file_name: String,
    /// Null when its author does not allow other programs to download it.
    download_url: Option<String>,
    #[serde(default)]
    file_length: u64,
    #[serde(default)]
    file_date: String,
    /// 1 for a release, 2 for beta, 3 for alpha.
    #[serde(default)]
    release_type: u32,
    #[serde(default)]
    is_available: bool,
    #[serde(default)]
    is_server_pack: Option<bool>,
    server_pack_file_id: Option<u32>,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    hashes: Vec<Hash>,
    #[serde(default)]
    dependencies: Vec<Dependency>,
}

#[derive(Clone, Debug, Deserialize)]
struct Hash {
    value: String,
    algo: u32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Dependency {
    mod_id: u32,
    relation_type: u32,
}

#[derive(Deserialize)]
struct Data<T> {
    data: T,
}

impl File {
    /// None when it may only be downloaded in a browser.
    pub fn remote(&self) -> Option<Remote> {
        let url = self.download_url.as_ref().filter(|url| !url.is_empty())?;
        let sum = self.hashes.iter().find(|hash| hash.algo == 1);
        Some(Remote {
            // Names of files can hold anything, but an address cannot.
            url: url
                .chars()
                .map(|one| match one {
                    ' ' | '[' | ']' | '{' | '}' | '"' | '\\' => web::encode(&one.to_string()),
                    one if one.is_ascii_graphic() => one.to_string(),
                    one => web::encode(&one.to_string()),
                })
                .collect(),
            size: self.file_length,
            sum: sum.map(|hash| hash.value.clone()).unwrap_or_default(),
        })
    }

    /// Whether its author says that only players need it.
    fn is_for_players(&self) -> bool {
        let says = |what: &str| self.game_versions.iter().any(|one| one == what);
        says("Client") && !says("Server")
    }
}

/// What a key can consist of, so that it cannot mean anything else on its way to the server.
pub fn is_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() < 200
        && (key.bytes()).all(|byte| byte.is_ascii_graphic() && !matches!(byte, b'"' | b'\\'))
}

/// Whether CurseForge accepts the key.
pub async fn check(key: &str) -> Result<(), Failure> {
    let url = format!("{API}/games/{MINECRAFT}");
    web::text(&url, Some(key), None).await.map(drop)
}

fn loader(kind: Kind) -> u32 {
    match kind {
        Kind::Forge => 1,
        Kind::Fabric => 4,
        Kind::NeoForge => 6,
        Kind::Vanilla | Kind::Paper => 0,
    }
}

/// The most popular ones that fit. For mods the version and loader of the server matter.
pub async fn search(
    key: &str,
    class: Class,
    text: &str,
    fits: Option<(&str, Kind)>,
) -> Result<Vec<Project>, Failure> {
    let mut url = format!(
        "{API}/mods/search?gameId={MINECRAFT}&classId={}&searchFilter={}&sortField=2&sortOrder=desc&pageSize=30",
        class as u32,
        web::encode(text)
    );
    if let Some((game, kind)) = fits {
        url += &format!(
            "&gameVersion={}&modLoaderType={}",
            web::encode(game),
            loader(kind)
        );
    }
    let found: Data<Vec<Project>> = web::json(&url, Some(key)).await?;
    Ok(found.data)
}

/// The newest file, a finished one if there is any.
async fn newest(key: &str, project: u32, fits: &str) -> Result<File, Failure> {
    let url = format!("{API}/mods/{project}/files?pageSize=50{fits}");
    let files: Data<Vec<File>> = web::json(&url, Some(key)).await?;
    let files = files.data.into_iter();
    let usable = files.filter(|one| one.is_available && one.is_server_pack != Some(true));
    usable
        .max_by(|a, b| {
            let rank = |one: &File| (one.release_type == 1, one.file_date.clone());
            rank(a).cmp(&rank(b))
        })
        .ok_or(Failure::Missing)
}

/// The query that finds only what fits.
fn fitting(game: Option<&str>, kind: Option<Kind>) -> String {
    let game = game.map(|game| format!("&gameVersion={}", web::encode(game)));
    let kind = kind.map(|kind| format!("&modLoaderType={}", loader(kind)));
    game.unwrap_or_default() + &kind.unwrap_or_default()
}

/// The versions of a modpack or a mod, the newest first.
pub async fn versions(
    key: &str,
    project: u32,
    game: Option<&str>,
    kind: Option<Kind>,
) -> Result<Vec<Version>, Failure> {
    const PAGE: usize = 50;
    let fits = fitting(game, kind);
    let mut files: Vec<File> = Vec::new();
    // Some have thousands of them, and nobody looks through so many.
    for page in 0..4 {
        let start = page * PAGE;
        let url = format!("{API}/mods/{project}/files?pageSize={PAGE}&index={start}{fits}");
        let some: Data<Vec<File>> = web::json(&url, Some(key)).await?;
        let is_last = some.data.len() < PAGE;
        files.extend(some.data);
        if is_last {
            break;
        }
    }
    files.retain(|one| one.is_available && one.is_server_pack != Some(true));
    files.sort_by(|a, b| b.file_date.cmp(&a.file_date));
    let version = |file: File| Version {
        id: file.id.to_string(),
        name: match file.display_name.trim() {
            "" => file.file_name,
            name => name.to_owned(),
        },
        finished: file.release_type == 1,
    };
    Ok(files.into_iter().map(version).collect())
}

async fn file(key: &str, project: u32, id: u32) -> Result<File, Failure> {
    let url = format!("{API}/mods/{project}/files/{id}");
    let found: Data<File> = web::json(&url, Some(key)).await?;
    Ok(found.data)
}

/// A version of a modpack, and what its makers offer for servers, if they do. Without a `chosen` file it
/// is the newest, with a `game` only among those for this version of it.
pub async fn pack(
    key: &str,
    project: u32,
    game: Option<&str>,
    chosen: Option<u32>,
) -> Result<(File, Option<File>), Failure> {
    let pack = match chosen {
        Some(id) => file(key, project, id).await?,
        None => newest(key, project, &fitting(game, None)).await?,
    };
    let server = match pack.server_pack_file_id.filter(|id| *id != 0) {
        None => None,
        Some(id) => Some(file(key, project, id).await?),
    };
    Ok((pack, server))
}

/// What a modpack says about itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub game: String,
    /// None for a loader that is not known here.
    pub loader: Option<(Kind, String)>,
    pub files: Vec<u32>,
}

pub fn manifest(text: &str) -> Option<Manifest> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Raw {
        minecraft: Minecraft,
        #[serde(default)]
        files: Vec<Needed>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Minecraft {
        version: String,
        #[serde(default)]
        mod_loaders: Vec<Loader>,
    }
    #[derive(Deserialize)]
    struct Loader {
        id: String,
        #[serde(default)]
        primary: bool,
    }
    #[derive(Deserialize)]
    struct Needed {
        #[serde(rename = "fileID")]
        file: u32,
    }
    let raw: Raw = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let loaders = &raw.minecraft.mod_loaders;
    let first = (loaders.iter().find(|one| one.primary)).or(loaders.first());
    let loader = first.and_then(|one| {
        let (name, version) = one.id.split_once('-')?;
        let kind = match name {
            "forge" => Kind::Forge,
            "neoforge" => Kind::NeoForge,
            "fabric" => Kind::Fabric,
            _ => return None,
        };
        // Some write the version of the game in front once more.
        let game = format!("{}-", raw.minecraft.version);
        Some((kind, version.trim_start_matches(&game).to_owned()))
    });
    Some(Manifest {
        game: raw.minecraft.version,
        loader,
        files: raw.files.into_iter().map(|one| one.file).collect(),
    })
}

/// Mods to put on a server, and the names of those that only a browser may download.
#[derive(Debug, Default)]
pub struct Mods {
    pub files: Vec<File>,
    pub blocked: Vec<String>,
}

/// Everything a modpack lists that a server needs.
pub async fn mods_of_pack(key: &str, ids: &[u32]) -> Result<Mods, Failure> {
    let mut mods = Mods::default();
    for some in ids.chunks(500) {
        let body = json!({ "fileIds": some });
        let files: Data<Vec<File>> = web::post(&format!("{API}/mods/files"), key, body).await?;
        let wanted: Vec<u32> = files.data.iter().map(|file| file.mod_id).collect();
        let projects = projects(key, &wanted).await?;
        for file in files.data {
            let project = projects.get(&file.mod_id);
            // Pictures and shaders are of no use to a server.
            let is_mod =
                project.is_none_or(|one| one.class_id.is_none_or(|id| id == Class::Mod as u32));
            if !is_mod || file.is_for_players() {
                continue;
            }
            mods.add(file, project);
        }
    }
    Ok(mods)
}

impl Mods {
    fn add(&mut self, file: File, project: Option<&Project>) {
        if file.remote().is_some() {
            self.files.push(file);
        } else {
            let name = project.map_or(&file.file_name, |project| &project.name);
            self.blocked.push(name.clone());
        }
    }
}

async fn projects(key: &str, ids: &[u32]) -> Result<HashMap<u32, Project>, Failure> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let body = json!({ "modIds": ids });
    let found: Data<Vec<Project>> = web::post(&format!("{API}/mods"), key, body).await?;
    Ok(found.data.into_iter().map(|one| (one.id, one)).collect())
}

/// What names of files of the same mod have in common: the letters before the version.
pub(super) fn stem(name: &str) -> String {
    let name = name.to_lowercase();
    let end = (name.char_indices())
        .zip(name.chars().skip(1))
        .find(|((_, one), next)| !one.is_alphanumeric() && next.is_ascii_digit())
        .map_or(name.len(), |((at, _), _)| at);
    let letters = name[..end].trim_end_matches(".jar").chars();
    let stem: String = letters.filter(|one| one.is_alphanumeric()).collect();
    // Without any letters in front it is only the same as itself.
    if stem.is_empty() { name } else { stem }
}

/// A mod with everything it needs, except for what is there already: by the number of its project,
/// or by the name of a file, because a server pack does not say which projects it is made of. A `chosen`
/// file of the mod itself is taken even when another one is there.
pub async fn with_needs(
    key: &str,
    project: u32,
    chosen: Option<u32>,
    game: &str,
    kind: Kind,
    has: &HashSet<u32>,
    names: &[String],
) -> Result<Mods, Failure> {
    let there: HashSet<String> = names.iter().map(|name| stem(name)).collect();
    let fits = fitting(Some(game), Some(kind));
    let mut mods = Mods::default();
    let mut seen = HashSet::from([project]);
    let mut open = vec![project];
    while let Some(id) = open.pop() {
        let chosen = chosen.filter(|_| id == project);
        if chosen.is_none() && has.contains(&id) {
            continue;
        }
        let found = match chosen {
            Some(chosen) => file(key, id, chosen).await,
            None => newest(key, id, &fits).await,
        };
        let file = match found {
            Ok(file) => file,
            Err(Failure::Missing) if id != project => {
                let known = projects(key, &[id]).await?;
                let name = known.get(&id).map(|one| one.name.clone());
                mods.blocked.push(name.unwrap_or_else(|| id.to_string()));
                continue;
            }
            Err(failure) => return Err(failure),
        };
        if chosen.is_none() && there.contains(&stem(&file.file_name)) {
            continue;
        }
        let needs = file
            .dependencies
            .iter()
            .filter(|one| one.relation_type == 3);
        open.extend(needs.map(|one| one.mod_id).filter(|id| seen.insert(*id)));
        if file.remote().is_none() {
            let known = projects(key, &[id]).await?;
            mods.add(file, known.get(&id));
        } else {
            mods.add(file, None);
        }
    }
    Ok(mods)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_and_names() {
        let text = r#"{"minecraft":{"version":"1.20.1","modLoaders":[{"id":"forge-47.4.13","primary":true}]},
            "files":[{"projectID":1,"fileID":22,"required":true}]}"#;
        let expected = Manifest {
            game: "1.20.1".into(),
            loader: Some((Kind::Forge, "47.4.13".into())),
            files: vec![22],
        };
        assert_eq!(manifest(text), Some(expected));
        assert_eq!(
            manifest(&text.replace("forge-", "quilt-")).unwrap().loader,
            None
        );
        assert_eq!(manifest("no json"), None);

        assert_eq!(stem("jei-1.20.1-forge-15.2.0.27.jar"), "jei");
        assert_eq!(stem("Just Enough Items_2.jar"), "justenoughitems");
        assert_eq!(stem("create2.jar"), "create2");
        assert_ne!(stem("[1.20.1] One.jar"), stem("[1.20.1] Two.jar"));
        assert!(is_key("$2a$10$abc.DEF/ghi"));
        for wrong in ["", "with space", "quote\"", "line\nbreak", "ż"] {
            assert!(!is_key(wrong), "{wrong}");
        }
    }
}
