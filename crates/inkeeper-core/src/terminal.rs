//! A shell of the user on the server, as a terminal shows it.

use crate::{command, connection::Connection};
use russh::ChannelMsg;
use tokio::sync::mpsc::UnboundedReceiver;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    pub columns: u16,
    pub lines: u16,
}

pub enum Input {
    Data(Vec<u8>),
    Size(Size),
}

/// The command for a shell that starts in this folder.
pub fn in_folder(folder: &[u8]) -> Vec<u8> {
    let mut command = b"cd -- ".to_vec();
    command.extend(command::quote(folder));
    command.extend(b"; exec \"${SHELL:-/bin/sh}\" -l");
    command
}

/// Runs a shell, or the command instead, until it ends, by itself or because nobody gives `input` any more. Returns its exit
/// status, if there is one.
pub async fn run(
    connection: &Connection,
    size: Size,
    command: Option<&[u8]>,
    mut input: UnboundedReceiver<Input>,
    output: impl Fn(&[u8]),
) -> Result<Option<u32>, russh::Error> {
    let (mut answers, channel) = connection.channel().await?.split();
    channel
        .request_pty(
            true,
            "xterm-256color",
            size.columns.into(),
            size.lines.into(),
            0,
            0,
            &[],
        )
        .await?;
    match command {
        None => channel.request_shell(true).await?,
        Some(command) => channel.exec(true, command).await?,
    }
    let mut status = None;
    let mut ended = false;
    let listen = async {
        while let Some(message) = answers.wait().await {
            match message {
                ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => output(&data),
                ChannelMsg::ExitStatus { exit_status } => {
                    status = Some(exit_status);
                    ended = true;
                }
                ChannelMsg::ExitSignal { .. } => ended = true,
                ChannelMsg::Failure => return Err(russh::Error::RequestDenied),
                _ => {}
            }
        }
        if ended {
            Ok(())
        } else {
            Err(russh::Error::Disconnect)
        }
    };
    let send = async {
        while let Some(input) = input.recv().await {
            match input {
                Input::Data(data) => channel.data(data.as_slice()).await?,
                Input::Size(size) => {
                    channel
                        .window_change(size.columns.into(), size.lines.into(), 0, 0)
                        .await?;
                }
            }
        }
        Ok::<_, russh::Error>(())
    };
    let result = tokio::select! {
        result = listen => result,
        result = send => match result {
            Ok(()) => { let _ = channel.close().await; Ok(()) }
            // Why it could not be sent is known best by who listens; usually the shell has ended.
            Err(error) => Err(error),
        },
    };
    result.map(|()| status)
}

/// All shells of a connection have the same parent, the process of the SSH server for it. Whoever has
/// the keys of a terminal is in its foreground: the shell itself, or the program it has started.
const PROGRAMS: &str = r#"ps -o tty=,pgid=,tpgid= --sort=start_time --ppid "$PPID" |
while read -r tty own front; do
    if [ "$tty" = '?' ]; then continue; fi
    if [ "$own" = "$front" ]; then echo; else ps -o comm= -p "$front" || echo; fi
done"#;

/// The program that runs in each terminal of this connection, from the oldest terminal to the newest.
/// It is empty where only the shell waits. None if the server cannot tell.
pub async fn programs(connection: &Connection) -> Option<Vec<String>> {
    let line = command::script(PROGRAMS, &[]);
    let output = command::run(connection, &line, None, command::LIMIT).await;
    let output = output
        .ok()
        .filter(|output| output.status == Some(0) && output.errors.is_empty())?;
    let names = String::from_utf8_lossy(&output.out);
    Some(names.lines().map(|name| name.trim().to_owned()).collect())
}
