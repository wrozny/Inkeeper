//! Runs commands on a server, over a channel of their own.

use crate::connection::Connection;
use russh::{ChannelMsg, ChannelWriteHalf, client::Msg};

/// More output than this is dropped, so that a chatty command cannot fill the memory.
pub const LIMIT: usize = 1024 * 1024;

#[derive(Debug, Default)]
pub struct Output {
    /// None when a signal ended the command.
    pub status: Option<u32>,
    pub out: Vec<u8>,
    pub errors: Vec<u8>,
    /// Some output was dropped.
    pub cut: bool,
}

/// Puts text into a shell command as one word that means exactly itself.
pub fn quote(word: &[u8]) -> Vec<u8> {
    let mut quoted = vec![b'\''];
    for byte in word {
        match byte {
            b'\'' => quoted.extend(br"'\''"),
            byte => quoted.push(*byte),
        }
    }
    quoted.push(b'\'');
    quoted
}

/// Closes the channel also when nobody waits for the command any more.
struct Open(Option<ChannelWriteHalf<Msg>>);

impl Drop for Open {
    fn drop(&mut self) {
        if let (Some(channel), Ok(runtime)) = (self.0.take(), tokio::runtime::Handle::try_current())
        {
            runtime.spawn(async move {
                let _ = channel.close().await;
            });
        }
    }
}

/// Runs a command line in the shell of the user and waits for its end. `input` goes to it at the
/// start; with `None` its input stays open, and closes when this is dropped.
pub async fn run(
    connection: &Connection,
    command: &[u8],
    input: Option<&[u8]>,
    limit: usize,
) -> Result<Output, russh::Error> {
    let (mut answers, channel) = connection.channel().await?.split();
    let open = Open(Some(channel));
    let channel = open.0.as_ref().expect("just put there");
    channel.exec(true, command).await?;
    if let Some(input) = input {
        channel.data(input).await?;
        channel.eof().await?;
    }
    let mut output = Output::default();
    let mut ended = false;
    while let Some(message) = answers.wait().await {
        let (to, data) = match message {
            ChannelMsg::Data { data } => (&mut output.out, data),
            ChannelMsg::ExtendedData { data, .. } => (&mut output.errors, data),
            ChannelMsg::ExitStatus { exit_status } => {
                output.status = Some(exit_status);
                ended = true;
                continue;
            }
            ChannelMsg::ExitSignal { .. } => {
                ended = true;
                continue;
            }
            ChannelMsg::Failure => return Err(russh::Error::RequestDenied),
            _ => continue,
        };
        let room = limit.saturating_sub(to.len());
        output.cut |= data.len() > room;
        to.extend(&data[..data.len().min(room)]);
    }
    if ended {
        Ok(output)
    } else {
        Err(russh::Error::Disconnect)
    }
}

/// A script for `sh`, whatever the shell of the user is, with its arguments.
pub fn script(script: &str, arguments: &[&[u8]]) -> Vec<u8> {
    let mut command = b"exec sh -c ".to_vec();
    command.extend(quote(script.as_bytes()));
    command.extend(b" sh");
    for argument in arguments {
        command.push(b' ');
        command.extend(quote(argument));
    }
    command
}
