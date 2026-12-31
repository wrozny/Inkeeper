//! Brings a Minecraft to another version of its modpack, mostly a newer one. Without a modpack it gets a
//! newer Paper, Fabric, Forge or NeoForge.
//!
//! The new version is set up in a draft like a new server, while the old one still runs. Then what does
//! not come from the pack is copied into it: the world, settings, mods that were added and files that
//! were changed. At the end the two folders change places. So the old one stays complete as a backup,
//! and until the last moment nothing has happened to it.

use super::{
    curseforge::{self, stem},
    minecraft::{
        About, Failure, GREG, Minecraft, Release, Site, State, Step, draft_name, greg_pack, home,
        install_all, look, said, switch, unpack,
    },
    versions::{self, Kind, Version},
};
use crate::{connection::Connection, transfer::Progress, web};
use std::{
    collections::{BTreeMap, HashSet},
    sync::atomic::Ordering,
};

/// Only matters when the old `start.sh` is gone.
const MEMORY: u32 = 4096;

#[derive(Clone, Debug, PartialEq)]
pub struct Updated {
    pub about: About,
    /// Where the old version is now.
    pub backup: String,
    /// Files that both the owner and the new version have changed. Those of the owner stay, and the
    /// others are in the folder `new-from-pack`.
    pub kept: Vec<String>,
    /// It ran before and does not start any more, with what it says.
    pub failed_start: Option<String>,
}

/// The chosen version of the pack or else the newest, for the same version of the game, if it is another
/// one than what is installed. With another version of the game the world would be converted, which has no way back.
async fn other(
    about: &About,
    key: Option<&str>,
    version: Option<&str>,
) -> Result<Option<Release>, Failure> {
    let release = if about.project != 0 {
        let key = key.ok_or(Failure::Key)?;
        let file = version.map(str::parse).transpose();
        let file = file.map_err(|_| Failure::NoVersion)?;
        Release::curse(key, about.project, Some(&about.game), file).await?
    } else if about.pack.starts_with(GREG) {
        Release::greg(version).await?
    } else {
        let newest = versions::newer_loader(about.kind, &about.game, &about.loader).await?;
        // There may be an even newer one than the user has seen.
        let wanted = newest.filter(|_| version != Some(&about.loader));
        let Some(loader) = wanted else {
            return Ok(None);
        };
        let program = versions::program(about.kind, &about.game, Some(&loader)).await?;
        Release::Plain(program.into())
    };
    let is_new = match &release {
        Release::Greg(greg) => greg.game == about.game && release.name() != about.pack,
        Release::Curse(_) => release.file() != about.file,
        Release::Plain(program) => program.loader != about.loader,
    };
    Ok(is_new.then_some(release))
}

/// Whether its makers offer other versions that can take its place. Of the plain game there is one for
/// each version of the game, and a newer game would convert the world.
pub fn has_versions(about: &About) -> bool {
    about.project != 0
        || about.pack.starts_with(GREG)
        || (about.pack.is_empty() && about.kind != Kind::Vanilla)
}

/// The versions of its pack for the same version of the game, the newest first, and the place of the one
/// that is installed. TerraFirmaGreg tells the version of the game only later. Without a pack they are the
/// installed loader and the one that is newer, if there is any.
pub async fn versions(
    about: &About,
    key: Option<&str>,
) -> Result<(Vec<Version>, Option<usize>), web::Failure> {
    let (all, installed) = if about.project != 0 {
        let key = key.ok_or(web::Failure::Refused)?;
        let all = curseforge::versions(key, about.project, Some(&about.game), None).await?;
        (all, about.file.to_string())
    } else if about.pack.is_empty() {
        let newer = versions::newer_loader(about.kind, &about.game, &about.loader).await?;
        let both = newer.into_iter().chain([about.loader.clone()]);
        let version = |id: String| Version {
            name: format!("{} {id}", about.kind.name()),
            id,
            finished: true,
        };
        (both.map(version).collect(), about.loader.clone())
    } else {
        let installed = about.pack.strip_prefix(GREG).unwrap_or_default();
        (versions::versions_of_greg().await?, installed.to_owned())
    };
    let place = all.iter().position(|one| one.id == installed);
    Ok((all, place))
}

/// The name of a newer version of the pack or the loader.
pub async fn newer(about: &About, key: Option<&str>) -> Result<Option<String>, Failure> {
    if about.pack.is_empty() {
        let newer = versions::newer_loader(about.kind, &about.game, &about.loader).await?;
        return Ok(newer.map(|version| format!("{} {version}", about.kind.name())));
    }
    let Some(release) = other(about, key, None).await? else {
        return Ok(None);
    };
    // Somebody who has chosen a beta can be ahead of the newest finished version.
    let (all, installed) = versions(about, key).await?;
    let is_ahead = installed.is_some_and(|place| place <= versions::best(&all));
    Ok((!is_ahead).then(|| release.name()))
}

/// To this version, or else to the newest. Dropping this leaves the server as it was, but maybe stopped.
pub async fn update(
    connection: &Connection,
    server: &Minecraft,
    version: Option<&str>,
    key: Option<&str>,
    progress: &Progress,
) -> Result<Updated, Failure> {
    progress.step.store(Step::Look as u32, Ordering::Relaxed);
    let host = look(connection).await?;
    if let Some(tool) = host.lacks.first() {
        return Err(Failure::ToolMissing(tool.clone()));
    }
    // As it is now: the window may have looked a while ago.
    let mut all = host.servers.iter();
    let server = all.find(|one| one.folder == server.folder);
    let server = server.ok_or(Failure::NoVersion)?.clone();
    let release = other(&server.about, key, version).await?;
    let release = release.ok_or(Failure::NoVersion)?;
    let is_plain = matches!(release, Release::Plain(_));
    let base = format!("{}/minecraft", home(connection).await?);
    let site = |draft: String| Site {
        connection,
        progress,
        key: key
            .filter(|key| curseforge::is_key(key))
            .unwrap_or_default(),
        draft: format!("{base}/{draft}"),
    };
    // The second one is for the version that is installed, when nobody has noted what it has brought.
    let (site, old) = (site(draft_name()), site(draft_name()));
    site.run("begin", &[], &[]).await?;

    let work = async {
        let (program, pack) = unpack(&site, &host, release).await?;
        let starts = install_all(&site, &host, &program).await?;
        let listed = list(&site, &old, &host, &server).await?;

        site.begins(Step::Finish, &[]);
        let lines = site.run("names", &[&server.folder, &listed], &[]).await?;
        let change = compare(&lines, &server.about.names, &pack.names);
        let mut about = About {
            kind: program.kind,
            loader: program.loader,
            java: program.java,
            pack: pack.name,
            file: pack.file,
            mods: pack.mods,
            names: pack.names,
            ..server.about.clone()
        };
        if is_plain {
            about.mods.clone_from(&server.about.mods);
            about.names.clone_from(&server.about.names);
        }
        for name in change.added.iter().filter(|_| !is_plain) {
            if let Some(project) = server.about.names.get(name) {
                about.mods.push(*project);
                about.names.insert(name.clone(), *project);
            }
        }
        site.describe(&about, MEMORY, &starts).await?;

        if server.state != State::Off {
            site.begins(Step::Stop, &[]);
            switch(connection, &server.folder, false).await?;
        }
        site.begins(Step::Copy, &[]);
        let arguments = [
            &server.folder,
            &listed,
            &change.leave.join("\n"),
            &change.drop.join("\n"),
        ];
        let lines = site
            .run("merge", &arguments.map(String::as_str), &[])
            .await?;
        let kept = lines.iter().filter_map(|line| line.strip_prefix("kept "));
        let kept = kept.map(str::to_owned).collect();
        site.begins(Step::Finish, &[]);
        let copies = about.copies.to_string();
        let lines = site.run("swap", &[&server.folder, &copies], &[]).await?;
        Ok(Updated {
            about,
            backup: said(&lines, "backup ").unwrap_or_default(),
            kept,
            failed_start: None,
        })
    };
    let mut updated = work.await;
    if updated.is_err() {
        let _ = site.run("drop", &[], &[]).await;
    }
    if server.about.file == 0 {
        let _ = old.run("drop", &[], &[]).await;
    }
    // Whether it is the new version or still the old one.
    if server.state != State::Off {
        let started = switch(connection, &server.folder, true).await;
        if let (Ok(updated), Err(failure)) = (&mut updated, started) {
            updated.failed_start = Some(match failure {
                Failure::Other(reason) => reason,
                failure => format!("{failure:?}"),
            });
        }
    }
    updated
}

/// Where it is written what the installed version has brought. Those that an earlier Inkeeper has set
/// up have no such list, so it is made from the same version once more. Without a pack there is none.
async fn list(
    site: &Site<'_>,
    old: &Site<'_>,
    host: &super::minecraft::Host,
    server: &Minecraft,
) -> Result<String, Failure> {
    if server.about.pack.is_empty() {
        return Ok(String::new());
    }
    let lines = site.run("listed", &[&server.folder], &[]).await?;
    if let Some(list) = said(&lines, "list ") {
        return Ok(list);
    }
    let version = server.about.pack.strip_prefix(GREG);
    let Release::Greg(greg) = Release::greg(Some(version.ok_or(Failure::NoVersion)?)).await? else {
        return Err(Failure::NoVersion);
    };
    old.run("begin", &[], &[]).await?;
    greg_pack(old, host, greg.pack).await?;
    old.run("remember", &[], &[]).await?;
    let lines = old.run("listed", &[&old.draft], &[]).await?;
    said(&lines, "list ").ok_or_else(|| Failure::Other(String::new()))
}

/// What happens to the mods that the owner has added or taken out.
#[derive(Debug, Default, PartialEq)]
struct Change {
    /// These come along.
    added: Vec<String>,
    /// Paths that stay behind, because the new version has another file of the same mod.
    leave: Vec<String>,
    /// Files of the new version that are taken out again.
    drop: Vec<String>,
}

/// `lines` are the names of the mods that the old version has brought (`was`), that are there now
/// (`has`), that were taken out (`off`) and that the new version brings (`new`).
fn compare(
    lines: &[String],
    projects: &BTreeMap<String, u32>,
    new_projects: &BTreeMap<String, u32>,
) -> Change {
    let all = |word: &str| -> Vec<&str> {
        let names = lines.iter().filter_map(|line| line.strip_prefix(word));
        names.collect()
    };
    let (was, has, off, new) = (all("was "), all("has "), all("off "), all("new "));
    // The same mod is one with the same name in front of the version, or the same project.
    let known = |names: &[&str], projects: &BTreeMap<String, u32>| -> HashSet<String> {
        let ids = names.iter().filter_map(|name| projects.get(*name));
        let ids = ids.map(|id| format!("#{id}"));
        names.iter().map(|name| stem(name)).chain(ids).collect()
    };
    let is_in = |name: &str, projects: &BTreeMap<String, u32>, among: &HashSet<String>| {
        let id = projects.get(name).map(|id| format!("#{id}"));
        among.contains(&stem(name)) || id.is_some_and(|id| among.contains(&id))
    };
    let (there, brought) = (known(&has, projects), known(&new, new_projects));
    let gone: Vec<&str> = (was.iter().copied())
        .filter(|name| !has.contains(name) && !is_in(name, projects, &there))
        .collect();
    let gone = known(&gone, projects);
    let (twice, added): (Vec<&str>, Vec<&str>) = (has.iter().copied())
        .filter(|name| !was.contains(name))
        .partition(|name| is_in(name, projects, &brought));
    let drop: Vec<&str> = (new.iter().copied())
        .filter(|name| is_in(name, new_projects, &gone))
        .collect();
    let dropped = known(&drop, new_projects);
    let older = off
        .iter()
        .filter(|name| is_in(name, projects, &dropped))
        .map(|name| format!("mods-removed/{name}"));
    Change {
        added: added.into_iter().map(str::to_owned).collect(),
        leave: (twice.iter().map(|name| format!("mods/{name}")))
            .chain(older)
            .collect(),
        drop: drop.into_iter().map(str::to_owned).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mods_of_the_owner() {
        let lines = [
            "was jei-1.0.jar",
            "was create-1.0.jar",
            "was map-1.0.jar",
            "was shader-1.0.jar",
            "has jei-1.0.jar",
            // Another version than that of the pack.
            "has create-1.5.jar",
            "has mine-3.jar",
            "has Renamed.jar",
            "has notes.txt",
            "off map-1.0.jar",
            "off other-1.jar",
            "new jei-1.1.jar",
            "new create-2.0.jar",
            "new map-1.1.jar",
            "new Better.jar",
        ];
        let lines = lines.map(str::to_owned);
        let ids = |name: &str| BTreeMap::from([(name.to_owned(), 7)]);
        let change = compare(&lines, &ids("Renamed.jar"), &ids("Better.jar"));
        let expected = Change {
            added: vec!["mine-3.jar".into(), "notes.txt".into()],
            leave: vec![
                "mods/create-1.5.jar".into(),
                "mods/Renamed.jar".into(),
                "mods-removed/map-1.0.jar".into(),
            ],
            drop: vec!["map-1.1.jar".into()],
        };
        assert_eq!(change, expected);
    }
}
