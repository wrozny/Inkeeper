//! Commands, run by the shell that comes with Git for Windows, or by the one of the system. Paths below `/home/ubuntu` lead into
//! the folder that plays the server; everything else is the one of the shell.

use russh::{ChannelMsg, server::Msg};
use std::{path::Path, path::PathBuf, process::Stdio};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

pub const HOME: &str = "/home/ubuntu";

/// The shell and where its programs are.
fn shell(root: &Path) -> (String, String) {
    let own = root.join("bin").display().to_string();
    if cfg!(windows) {
        let git = r"C:\Program Files\Git";
        (
            format!(r"{git}\usr\bin\sh.exe"),
            // Newer ones have the second folder, older ones the third.
            // The own ones play what the ones of Git cannot do.
            format!(r"{own};{git}\usr\bin;{git}\ucrt64\bin;{git}\mingw64\bin"),
        )
    } else {
        let system = std::env::var("PATH").unwrap_or_default();
        ("sh".into(), format!("{own}:{system}"))
    }
}

/// The home folder as the shell calls it, like `/c/Users/…`.
pub fn real_home(root: &Path) -> String {
    let path = root.join("home").join("ubuntu").display().to_string();
    let path = path.trim_start_matches(r"\\?\").replace('\\', "/");
    match path.split_once(':') {
        Some((drive, rest)) => format!("/{}{rest}", drive.to_lowercase()),
        None => path,
    }
}

async fn forward(
    mut from: impl AsyncRead + Unpin,
    to: &russh::ChannelWriteHalf<Msg>,
    errors: bool,
    home: &str,
    terminal: bool,
) {
    let mut part = vec![0; 32 * 1024];
    while let Ok(length @ 1..) = from.read(&mut part).await {
        let text = &part[..length];
        let text = match std::str::from_utf8(text) {
            Ok(text) if terminal => text.replace(home, HOME).replace('\n', "\r\n").into_bytes(),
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

/// With `terminal` it echoes what is typed and ends lines as a terminal does, without being one.
pub async fn run(channel: russh::Channel<Msg>, command: String, root: PathBuf, terminal: bool) {
    let home = real_home(&root);
    let (shell, programs) = shell(&root);
    let mut child = tokio::process::Command::new(shell)
        .args(["-c", "eval \"$COMMAND\""])
        .env("COMMAND", command.replace(HOME, &home))
        .env("PATH", programs)
        .env("HOME", &home)
        .current_dir(root.join("home").join("ubuntu"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("a shell: on Windows the one of Git");
    let (mut from, to) = channel.split();
    let mut input = child.stdin.take();
    let listen = async {
        while let Some(message) = from.wait().await {
            match message {
                ChannelMsg::Data { data } => {
                    let mut data = data.to_vec();
                    if terminal {
                        if data == [4] {
                            input = None;
                            continue;
                        }
                        let text = String::from_utf8_lossy(&data).replace('\r', "\n");
                        let _ = to.data_bytes(text.replace('\n', "\r\n").into_bytes()).await;
                        data = text.into_bytes();
                    }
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
            forward(out, &to, false, &home, terminal),
            forward(errors, &to, true, &home, terminal)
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
