//! Runs a script on the server as administrator, after the user has agreed to what it does.

use crate::{
    command::{self, Output},
    connection::Connection,
};

#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// `sudo` wants the password of the user.
    PasswordNeeded,
    PasswordWrong,
    /// There is no `sudo`, or the user may not use it.
    NoAdmin,
    Other(String),
    Gone(String),
}

/// The first line of the input is the password for `sudo`, or empty.
const ASK: &str = r#"
export LC_ALL=C
with=$1 script=$2
shift 2
set -- "$(id -un)" "$HOME" "$@"
IFS= read -r password
if [ "$(id -u)" = 0 ]; then sh -c "$script" sh "$@" < /dev/null
elif ! command -v sudo >/dev/null; then echo "sudo: not found" >&2; exit 1
elif [ "$with" = password ]; then printf '%s\n' "$password" | sudo -k -S -p '' sh -c "$script" sh "$@"
else sudo -n sh -c "$script" sh "$@" < /dev/null; fi
"#;

/// Tells that `sudo` has let the script in, so that no message of the script is taken for one of it.
const BEGAN: &str = "inkeeper is administrator\n";

/// The script finds its arguments as usual. `$user` and `$home` are those of the one who is logged in.
pub async fn run(
    connection: &Connection,
    script: &str,
    arguments: &[&str],
    password: Option<&str>,
) -> Result<Output, Failure> {
    let script = format!(
        "exec < /dev/null\nprintf '%s' '{BEGAN}'\nuser=$1 home=$2\nshift 2\n\
         export LC_ALL=C PATH=\"$PATH:/usr/local/sbin:/usr/sbin:/sbin\"\n{script}"
    );
    let with = if password.is_some() { "password" } else { "" };
    let mut input = password
        .unwrap_or_default()
        .replace(['\n', '\r'], "")
        .into_bytes();
    input.push(b'\n');
    let mut all = vec![with, script.as_str()];
    all.extend(arguments);
    let all: Vec<&[u8]> = all.into_iter().map(str::as_bytes).collect();
    let line = command::script(ASK, &all);
    let mut output = command::run(connection, &line, Some(&input), command::LIMIT)
        .await
        .map_err(|error| Failure::Gone(error.to_string()))?;
    if output.out.starts_with(BEGAN.as_bytes()) {
        output.out.drain(..BEGAN.len());
        return Ok(output);
    }
    let said = String::from_utf8_lossy(&output.errors);
    let has = |part: &str| said.to_lowercase().contains(part);
    Err(
        if password.is_none() && (has("password is required") || has("a terminal is required")) {
            Failure::PasswordNeeded
        } else if has("incorrect password") || has("no password was provided") {
            Failure::PasswordWrong
        } else if has("not found")
            || has("may not run sudo")
            || has("not in the sudoers")
            || has("not allowed")
        {
            Failure::NoAdmin
        } else {
            Failure::Other(said.trim().to_owned())
        },
    )
}

/// The same for a script that has to succeed. Gives what it says.
pub async fn done(
    connection: &Connection,
    script: &str,
    arguments: &[&str],
    password: Option<&str>,
) -> Result<String, Failure> {
    let output = run(connection, script, arguments, password).await?;
    if output.status == Some(0) {
        return Ok(String::from_utf8_lossy(&output.out).into_owned());
    }
    let said = String::from_utf8_lossy(&output.errors);
    Err(Failure::Other(said.trim().to_owned()))
}
