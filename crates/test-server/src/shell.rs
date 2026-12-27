//! Commands, run by the shell that comes with Git for Windows. Paths below `/home/ubuntu` lead into
//! the folder that plays the server; everything else is the one of the shell.

use russh::{ChannelMsg, server::Msg};
use std::{path::Path, path::PathBuf, process::Stdio};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

pub const HOME: &str = "/home/ubuntu";
pub const GIT: &str = r"C:\Program Files\Git";

/// The home folder as the shell calls it, like `/c/Users/…`.
pub fn real_home(root: &Path) -> String {
    let path = root.join("home").join("ubuntu").display().to_string();
    let path = path.trim_start_matches(r"\\?\").replace('\\', "/");
    let (drive, rest) = path.split_once(':').expect("a full path");
    format!("/{}{rest}", drive.to_lowercase())
}

async fn forward(
    mut from: impl AsyncRead + Unpin,
    to: &russh::ChannelWriteHalf<Msg>,
    errors: bool,
    home: &str,
) {
    let mut part = vec![0; 32 * 1024];
    while let Ok(length @ 1..) = from.read(&mut part).await {
        let text = &part[..length];
        let text = match std::str::from_utf8(text) {
            Ok(text) => text.replace(home, HOME).into_bytes(),
            Err(_) => text.to_vec(),
        };
        let _ = if errors {
            to.extended_data_bytes(1, text).await
        } else {
            to.data_bytes(text).await
        };
    }
}

pub async fn run(channel: russh::Channel<Msg>, command: String, root: PathBuf) {
    let home = real_home(&root);
    let mut child = tokio::process::Command::new(format!(r"{GIT}\usr\bin\sh.exe"))
        .args(["-c", "eval \"$COMMAND\""])
        .env("COMMAND", command.replace(HOME, &home))
        .env(
            "PATH",
            format!(
                r"{GIT}\usr\bin;{GIT}\mingw64\bin;{}",
                root.join("bin").display()
            ),
        )
        .env("HOME", &home)
        .current_dir(root.join("home").join("ubuntu"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("Git for Windows");
    let (mut from, to) = channel.split();
    let mut input = child.stdin.take();
    let listen = async {
        while let Some(message) = from.wait().await {
            match message {
                ChannelMsg::Data { data } => {
                    if let Some(input) = &mut input {
                        let _ = input.write_all(&data).await;
                        let _ = input.flush().await;
                    }
                }
                ChannelMsg::Eof | ChannelMsg::Close => input = None,
                _ => {}
            }
        }
        input = None;
        std::future::pending::<()>().await;
    };
    let work = async {
        let (out, errors) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
        tokio::join!(
            forward(out, &to, false, &home),
            forward(errors, &to, true, &home)
        );
        let status = child.wait().await.ok().and_then(|status| status.code());
        let _ = to.exit_status(status.unwrap_or(255) as u32).await;
        let _ = to.eof().await;
        let _ = to.close().await;
    };
    tokio::select! {
        () = listen => {}
        () = work => {}
    }
}
