//! A shell of the user on the server, as a terminal shows it.

use crate::connection::Connection;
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

/// Runs a shell until it ends, by itself or because nobody gives `input` any more. Returns its exit
/// status, if there is one.
pub async fn run(
    connection: &Connection,
    size: Size,
    folder: Option<&[u8]>,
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
    match folder {
        None => channel.request_shell(true).await?,
        Some(folder) => {
            let mut command = b"cd -- ".to_vec();
            command.extend(crate::command::quote(folder));
            command.extend(b"; exec \"${SHELL:-/bin/sh}\" -l");
            channel.exec(true, command).await?;
        }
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
