//! Which versions of Minecraft and of its mod loaders there are, and where to get them.

use crate::web::{self, Failure};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// What the server runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Vanilla,
    Paper,
    Fabric,
    Forge,
    NeoForge,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Vanilla => "Vanilla",
            Self::Paper => "Paper",
            Self::Fabric => "Fabric",
            Self::Forge => "Forge",
            Self::NeoForge => "NeoForge",
        }
    }
}

/// A file somewhere on the internet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Remote {
    pub url: String,
    /// Bytes, 0 while unknown.
    pub size: u64,
    /// SHA-1 or SHA-256 in hex, told apart by the length. Empty when nobody says it.
    pub sum: String,
}

/// Everything that is needed to run one kind in one version.
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub kind: Kind,
    pub game: String,
    /// The version of the loader, empty for the plain game.
    pub loader: String,
    pub java: u32,
    /// The server itself, or the installer of the loader.
    pub file: Remote,
}

const GAMES: &str = "https://launchermeta.mojang.com/mc/game/version_manifest_v2.json";
const PAPER: &str = "https://fill.papermc.io/v3/projects/paper";
const FABRIC: &str = "https://meta.fabricmc.net/v2/versions";
const FORGE: &str =
    "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json";
const NEOFORGE: &str =
    "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge";

#[derive(Deserialize)]
struct Games {
    versions: Vec<Game>,
}
#[derive(Deserialize)]
struct Game {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    url: String,
}
#[derive(Deserialize)]
struct Details {
    #[serde(rename = "javaVersion")]
    java: Option<Java>,
    downloads: HashMap<String, Download>,
}
#[derive(Deserialize)]
struct Java {
    #[serde(rename = "majorVersion")]
    major: u32,
}
#[derive(Deserialize)]
struct Download {
    url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    sha1: String,
}

/// Numbers of a version, to compare it. Words in it count as nothing.
pub(crate) fn numbers(version: &str) -> Vec<u32> {
    let parts = version.split(['.', '-', '+']);
    parts.map(|part| part.parse().unwrap_or(0)).collect()
}

/// Older ones have other installers and other ways to start.
fn is_known(game: &str) -> bool {
    numbers(game) >= vec![1, 12, 2]
}

async fn games_of_mojang() -> Result<Vec<Game>, Failure> {
    let games: Games = web::json(GAMES, None).await?;
    let wanted = |game: &Game| game.kind == "release" && is_known(&game.id);
    Ok(games.versions.into_iter().filter(wanted).collect())
}

/// The version of the game a NeoForge is for: 21.1.93 is for 1.21.1, and 26.4.1.7 for 26.4.1.
fn game_of_neoforge(version: &str) -> Option<String> {
    let mut parts = version.split(['.', '-']).map(str::parse::<u32>);
    let (first, second) = (parts.next()?.ok()?, parts.next()?.ok()?);
    let third = parts.next()?.ok()?;
    match (first, second, third) {
        (0, ..) => None,
        (..26, 0, _) => Some(format!("1.{first}")),
        (..26, ..) => Some(format!("1.{first}.{second}")),
        (_, _, 0) => Some(format!("{first}.{second}")),
        _ => Some(format!("{first}.{second}.{third}")),
    }
}

#[derive(Deserialize)]
struct NeoForges {
    versions: Vec<String>,
}

async fn neoforges() -> Result<Vec<(String, String)>, Failure> {
    let all: NeoForges = web::json(NEOFORGE, None).await?;
    let with_game = |version: String| Some((game_of_neoforge(&version)?, version));
    Ok(all.versions.into_iter().filter_map(with_game).collect())
}

#[derive(Deserialize)]
struct Promotions {
    promos: HashMap<String, String>,
}

/// The versions of the game a kind is made for, the newest first.
pub async fn games(kind: Kind) -> Result<Vec<String>, Failure> {
    let known = async {
        let games = games_of_mojang().await?;
        Ok(games.into_iter().map(|game| game.id).collect::<Vec<_>>())
    };
    let made_for = async {
        Ok(match kind {
            Kind::Vanilla => None,
            Kind::Paper => {
                #[derive(Deserialize)]
                struct Paper {
                    versions: HashMap<String, Vec<String>>,
                }
                let paper: Paper = web::json(PAPER, None).await?;
                Some(paper.versions.into_values().flatten().collect::<Vec<_>>())
            }
            Kind::Fabric => {
                #[derive(Deserialize)]
                struct Fabric {
                    version: String,
                }
                let all: Vec<Fabric> = web::json(&format!("{FABRIC}/game"), None).await?;
                Some(all.into_iter().map(|one| one.version).collect())
            }
            Kind::Forge => {
                let all: Promotions = web::json(FORGE, None).await?;
                let game = |name: String| Some(name.rsplit_once('-')?.0.to_owned());
                Some(all.promos.into_keys().filter_map(game).collect())
            }
            Kind::NeoForge => Some(neoforges().await?.into_iter().map(|one| one.0).collect()),
        })
    };
    let (mut known, made_for) = tokio::try_join!(known, made_for)?;
    if let Some(made_for) = made_for {
        known.retain(|game| made_for.contains(game));
    }
    Ok(known)
}

/// The version of the loader, or the recommended one, and its file. The plain game has none.
async fn loader(
    kind: Kind,
    game: &str,
    version: Option<&str>,
) -> Result<Option<(String, Remote)>, Failure> {
    Ok(match kind {
        Kind::Vanilla => None,
        Kind::Paper => Some(paper(game).await?),
        Kind::Fabric => Some(fabric(game, version).await?),
        Kind::Forge => Some(forge(game, version).await?),
        Kind::NeoForge => Some(neoforge(game, version).await?),
    })
}

/// The loader to change to from the installed one, if there is a newer one for the same game.
pub async fn newer_loader(
    kind: Kind,
    game: &str,
    installed: &str,
) -> Result<Option<String>, Failure> {
    let best = loader(kind, game, None).await?;
    let is_newer = |(version, _): &(String, _)| rank(version) > rank(installed);
    Ok(best.filter(is_newer).map(|(version, _)| version))
}

/// What puts the versions of one loader in their order: a beta comes before the finished one.
fn rank(version: &str) -> (Vec<u32>, bool) {
    let plain = version.split('-').next().unwrap_or_default();
    (numbers(plain), plain == version)
}

/// Finds out what a version needs. Without a loader version it takes the one that is recommended.
pub async fn program(kind: Kind, game: &str, version: Option<&str>) -> Result<Program, Failure> {
    let details = async {
        let games = games_of_mojang().await?;
        let found = games.into_iter().find(|one| one.id == game);
        web::json::<Details>(&found.ok_or(Failure::Missing)?.url, None).await
    };
    let (mut details, of_loader) = tokio::try_join!(details, loader(kind, game, version))?;
    let java = details.java.map_or(8, |java| java.major);
    let (loader, file) = match of_loader {
        Some(found) => found,
        None => {
            let server = details.downloads.remove("server").ok_or(Failure::Missing)?;
            let (url, size, sum) = (server.url, server.size, server.sha1);
            (String::new(), Remote { url, size, sum })
        }
    };
    Ok(Program {
        kind,
        game: game.to_owned(),
        loader,
        // There is no build of Java 16 any more, and the next one runs the same.
        java: if java == 16 { 17 } else { java },
        file,
    })
}

async fn paper(game: &str) -> Result<(String, Remote), Failure> {
    #[derive(Deserialize)]
    struct Build {
        id: u32,
        downloads: HashMap<String, File>,
    }
    #[derive(Deserialize)]
    struct File {
        url: String,
        size: u64,
        checksums: HashMap<String, String>,
    }
    let url = format!("{PAPER}/versions/{}/builds/latest", web::encode(game));
    let mut build: Build = web::json(&url, None).await?;
    let file = build.downloads.remove("server:default");
    let mut file = file.ok_or(Failure::Missing)?;
    let sum = file.checksums.remove("sha256").unwrap_or_default();
    let (url, size) = (file.url, file.size);
    Ok((build.id.to_string(), Remote { url, size, sum }))
}

async fn fabric(game: &str, loader: Option<&str>) -> Result<(String, Remote), Failure> {
    #[derive(Deserialize)]
    struct One {
        version: String,
        stable: bool,
    }
    let newest = async |what: &str| {
        let all: Vec<One> = web::json(&format!("{FABRIC}/{what}"), None).await?;
        let best = all.iter().find(|one| one.stable).or(all.first());
        best.map(|one| one.version.clone()).ok_or(Failure::Missing)
    };
    let loader = match loader {
        Some(loader) => loader.to_owned(),
        None => newest("loader").await?,
    };
    let installer = newest("installer").await?;
    let game = web::encode(game);
    let url = format!(
        "{FABRIC}/loader/{game}/{}/{installer}/server/jar",
        web::encode(&loader)
    );
    // It is made for the one who asks, so nobody knows its sum.
    let file = Remote {
        url,
        ..Default::default()
    };
    Ok((loader, file))
}

async fn forge(game: &str, loader: Option<&str>) -> Result<(String, Remote), Failure> {
    let loader = match loader {
        Some(loader) => loader.to_owned(),
        None => {
            let mut all: Promotions = web::json(FORGE, None).await?;
            let mut take = |which: &str| all.promos.remove(&format!("{game}-{which}"));
            let found = take("recommended").or_else(|| take("latest"));
            found.ok_or(Failure::Missing)?
        }
    };
    let full = format!("{game}-{loader}");
    let url = format!(
        "https://maven.minecraftforge.net/net/minecraftforge/forge/{full}/forge-{full}-installer.jar"
    );
    Ok((loader, with_sum(url).await?))
}

async fn neoforge(game: &str, loader: Option<&str>) -> Result<(String, Remote), Failure> {
    let loader = match loader {
        Some(loader) => loader.to_owned(),
        None => {
            let all = neoforges().await?.into_iter();
            let fitting = all.filter(|(for_game, _)| for_game == game);
            let best = fitting.max_by_key(|(_, one)| (!one.contains('-'), numbers(one)));
            best.ok_or(Failure::Missing)?.1
        }
    };
    // The first ones were still called Forge.
    let (name, full) = if game == "1.20.1" {
        ("forge", format!("{game}-{loader}"))
    } else {
        ("neoforge", loader.clone())
    };
    let url = format!(
        "https://maven.neoforged.net/releases/net/neoforged/{name}/{full}/{name}-{full}-installer.jar"
    );
    Ok((loader, with_sum(url).await?))
}

/// Maven keeps the sum of a file beside it.
async fn with_sum(url: String) -> Result<Remote, Failure> {
    let sum = web::text(&format!("{url}.sha1"), None, None).await?;
    Ok(Remote {
        url,
        size: 0,
        sum: sum.trim().to_owned(),
    })
}

/// A Java for this server. The names of the processor are those of `uname -m`. None when there is no
/// build for it.
pub async fn java(major: u32, processor: &str, musl: bool) -> Result<Option<Remote>, Failure> {
    #[derive(Deserialize)]
    struct Asset {
        binary: Binary,
    }
    #[derive(Deserialize)]
    struct Binary {
        package: Package,
    }
    #[derive(Deserialize)]
    struct Package {
        link: String,
        checksum: String,
        size: u64,
    }
    let processor = match processor {
        "x86_64" | "amd64" => "x64",
        "aarch64" | "arm64" => "aarch64",
        _ => return Ok(None),
    };
    let system = if musl { "alpine-linux" } else { "linux" };
    let url = format!(
        "https://api.adoptium.net/v3/assets/latest/{major}/hotspot?architecture={processor}&image_type=jre&os={system}&vendor=eclipse"
    );
    let assets: Vec<Asset> = web::json(&url, None).await?;
    Ok(assets.into_iter().next().map(|asset| Remote {
        url: asset.binary.package.link,
        size: asset.binary.package.size,
        sum: asset.binary.package.checksum,
    }))
}

/// A version of a modpack or a mod that can be chosen.
#[derive(Clone, Debug, PartialEq)]
pub struct Version {
    /// The tag of a release, or the number of a file on CurseForge.
    pub id: String,
    pub name: String,
    /// Its makers call it finished, not a beta.
    pub finished: bool,
}

/// The place of the one to take when nobody chooses: the newest that is finished, if there is any.
pub fn best(versions: &[Version]) -> usize {
    let place = versions.iter().position(|one| one.finished);
    place.unwrap_or(0)
}

const GREG: &str = "https://api.github.com/repos/TerraFirmaGreg-Team/Modpack-Modern/releases";

/// The versions of TerraFirmaGreg that have a server pack, the newest first.
pub async fn versions_of_greg() -> Result<Vec<Version>, Failure> {
    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
        #[serde(default)]
        prerelease: bool,
        #[serde(default)]
        draft: bool,
        assets: Vec<Asset>,
    }
    #[derive(Deserialize)]
    struct Asset {
        name: String,
    }
    let releases: Vec<Release> = web::json(&format!("{GREG}?per_page=100"), None).await?;
    let usable = releases.into_iter().filter(|release| {
        let has = |ending: &str| release.assets.iter().any(|one| one.name.ends_with(ending));
        !release.draft && has("-serverpack.zip") && has("-docker.yml")
    });
    let versions = usable.map(|release| Version {
        id: release.tag_name.clone(),
        name: release.tag_name,
        finished: !release.prerelease,
    });
    Ok(versions.collect())
}

/// The server pack of TerraFirmaGreg, which its makers offer to everybody.
#[derive(Clone, Debug)]
pub struct Greg {
    pub version: String,
    pub pack: Remote,
    pub game: String,
    pub forge: String,
}

/// The newest version, or one of an earlier day.
pub async fn terrafirmagreg(version: Option<&str>) -> Result<Greg, Failure> {
    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
        assets: Vec<Asset>,
    }
    #[derive(Deserialize)]
    struct Asset {
        name: String,
        size: u64,
        browser_download_url: String,
        #[serde(default)]
        digest: Option<String>,
    }
    let which = version.map_or("latest".into(), |tag| format!("tags/{}", web::encode(tag)));
    let url = format!("{GREG}/{which}");
    let release: Release = web::json(&url, None).await?;
    let find = |ending: &str| release.assets.iter().find(|one| one.name.ends_with(ending));
    let pack = find("-serverpack.zip").ok_or(Failure::Missing)?;
    // Made for Docker, but it says in a few lines what the pack runs on.
    let recipe = find("-docker.yml").ok_or(Failure::Missing)?;
    let recipe = web::text(&recipe.browser_download_url, None, None).await?;
    let value = |name: &str| {
        let lines = recipe
            .lines()
            .filter_map(|line| line.trim().split_once(':'));
        let mut values = lines.filter(|(key, _)| *key == name);
        let value = values
            .next()
            .map(|(_, value)| value.trim().trim_matches('"'));
        value.map(str::to_owned).ok_or(Failure::Missing)
    };
    let sum = pack.digest.as_deref().unwrap_or_default();
    Ok(Greg {
        version: release.tag_name.clone(),
        pack: Remote {
            url: pack.browser_download_url.clone(),
            size: pack.size,
            sum: sum.trim_start_matches("sha256:").to_owned(),
        },
        game: value("VERSION")?,
        forge: value("FORGE_VERSION")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_of_loaders() {
        for (version, game) in [
            ("20.2.93", Some("1.20.2")),
            ("21.0.167", Some("1.21")),
            ("21.1.93", Some("1.21.1")),
            ("21.11.3-beta", Some("1.21.11")),
            ("26.4.0.31-beta", Some("26.4")),
            ("26.4.1.7-beta", Some("26.4.1")),
            ("0.25w14craftmine.3-beta", None),
        ] {
            assert_eq!(game_of_neoforge(version).as_deref(), game, "{version}");
        }
        assert!(rank("47.4.14") > rank("47.4.9") && rank("196") > rank("99"));
        assert!(rank("21.1.93") > rank("21.1.93-beta") && rank("21.1.94-beta") > rank("21.1.93"));
        assert!(is_known("1.12.2") && is_known("1.20.1") && is_known("26.4"));
        assert!(!is_known("1.12") && !is_known("1.8.9"));
    }
}
