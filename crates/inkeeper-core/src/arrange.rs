//! Makes, renames and moves files on a server. Nothing that exists is ever replaced.

use crate::{
    command,
    connection::Connection,
    files::{self, Files, Problem},
};

#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// Something has this name already.
    Taken,
    /// The server or the login would not work without it.
    Protected,
    /// A folder cannot go into itself.
    Inside,
    Server(Problem),
}

impl From<Problem> for Failure {
    fn from(problem: Problem) -> Self {
        Self::Server(problem)
    }
}

/// Whether a file on Linux can be called like this.
pub fn is_name(name: &[u8]) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name != b"."
        && name != b".."
        && !name.contains(&b'/')
        && !name.contains(&0)
}

async fn has_to_be_free(files: &Files, path: &[u8]) -> Result<(), Failure> {
    match files.is_folder_itself(path).await {
        Err(Problem::Missing) => Ok(()),
        Err(problem) => Err(problem.into()),
        Ok(_) => Err(Failure::Taken),
    }
}

/// Makes an empty file or a folder and tells its path.
pub async fn make(
    files: &Files,
    folder: &[u8],
    name: &[u8],
    is_folder: bool,
) -> Result<Vec<u8>, Failure> {
    let path = files::join(folder, name);
    has_to_be_free(files, &path).await?;
    if is_folder {
        files.make_folder(&path).await?;
    } else {
        let file = files.create_file(&path).await?;
        files.close_written(file).await?;
    }
    Ok(path)
}

pub async fn rename(files: &Files, path: &[u8], name: &[u8]) -> Result<Vec<u8>, Failure> {
    let to = files::join(files::split(path).0, name);
    has_to_stay(files, path).await?;
    has_to_be_free(files, &to).await?;
    files.rename(path, &to).await?;
    Ok(to)
}

/// Moves a file or a folder into another folder and tells its new path.
pub async fn move_into(
    connection: &Connection,
    files: &Files,
    path: &[u8],
    folder: &[u8],
) -> Result<Vec<u8>, Failure> {
    has_to_stay(files, path).await?;
    // A link could hide that the folder is inside.
    let real = files.real_path(folder).await?;
    if is_inside(&real, &files.real_path(path).await?) && files.is_folder_itself(path).await? {
        return Err(Failure::Inside);
    }
    let to = files::join(folder, files::split(path).1);
    has_to_be_free(files, &to).await?;
    match files.rename(path, &to).await {
        // SFTP cannot rename from one disk to another, and says only that it failed.
        Err(Problem::Other(reason)) => {
            let line = command::script(MOVE, &[path, &to]);
            let output = command::run(connection, &line, None, command::LIMIT).await;
            let output = output.map_err(|error| Problem::Gone(error.to_string()))?;
            let said = String::from_utf8_lossy(&output.errors);
            match output.status {
                Some(0) => Ok(to),
                Some(91) => Err(Failure::Taken),
                _ if said.contains("Permission denied") => Err(Problem::Denied.into()),
                _ if said.trim().is_empty() => Err(Problem::Other(reason).into()),
                _ => Err(Problem::Other(said.trim().to_owned()).into()),
            }
        }
        result => {
            result?;
            Ok(to)
        }
    }
}

const MOVE: &str = r#"
export LC_ALL=C
[ ! -e "$2" ] && [ ! -L "$2" ] || exit 91
exec mv -- "$1" "$2" < /dev/null
"#;

/// Whether a path is this folder or below it.
pub fn is_inside(path: &[u8], folder: &[u8]) -> bool {
    let below = path.strip_prefix(folder);
    below.is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/") || folder.ends_with(b"/"))
}

async fn has_to_stay(files: &Files, path: &[u8]) -> Result<(), Failure> {
    let home = files.home().await?;
    let (parent, name) = files::split(path);
    let parent = files.real_path(parent).await?;
    if files::is_protected(&files::join(&parent, name), &home) {
        return Err(Failure::Protected);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_places() {
        for name in ["a", ".env", "a b", "-rf", "..."] {
            assert!(is_name(name.as_bytes()), "{name}");
        }
        for name in ["", ".", "..", "a/b", "a\0"] {
            assert!(!is_name(name.as_bytes()), "{name}");
        }
        assert!(is_inside(b"/a/b", b"/a") && is_inside(b"/a", b"/a") && is_inside(b"/a", b"/"));
        assert!(!is_inside(b"/ab", b"/a") && !is_inside(b"/a", b"/a/b"));
    }
}
