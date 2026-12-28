//! Runs commands on a server, over a channel of their own.

use crate::connection::Connection;
use russh::{ChannelMsg, ChannelWriteHalf, client::Msg};
use std::io::Write;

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
    work(connection, command, input, true, limit, None).await
}

/// The same, but what the command says goes to `sink` instead, however much it is. An error of the
/// sink comes back as `russh::Error::IO`. Needs a runtime with several threads.
pub async fn run_into(
    connection: &Connection,
    command: &[u8],
    sink: &mut (dyn Write + Send),
) -> Result<Output, russh::Error> {
    work(connection, command, None, true, LIMIT, Some(sink)).await
}

/// The same with some input, after which the input stays open. So the command can tell from its end
/// that nobody waits any more.
pub(crate) async fn run_watched(
    connection: &Connection,
    command: &[u8],
    input: &[u8],
    sink: &mut (dyn Write + Send),
) -> Result<Output, russh::Error> {
    work(connection, command, Some(input), false, LIMIT, Some(sink)).await
}

async fn work(
    connection: &Connection,
    command: &[u8],
    input: Option<&[u8]>,
    ends: bool,
    limit: usize,
    mut sink: Option<&mut (dyn Write + Send)>,
) -> Result<Output, russh::Error> {
    let (mut answers, channel) = connection.channel().await?.split();
    let open = Open(Some(channel));
    let channel = open.0.as_ref().expect("just put there");
    channel.exec(true, command).await?;
    if let Some(input) = input {
        channel.data(input).await?;
        if ends {
            channel.eof().await?;
        }
    }
    let mut output = Output::default();
    let mut ended = false;
    while let Some(message) = answers.wait().await {
        let (to, data) = match message {
            ChannelMsg::Data { data } if sink.is_some() => {
                let sink = sink.as_mut().expect("just looked");
                tokio::task::block_in_place(|| sink.write_all(&data)).map_err(russh::Error::IO)?;
                continue;
            }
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

/// Shell functions for scripts that make something new. `free` sets `place` to a name in a folder
/// that nothing has, like `name (2).ext`; a folder keeps its dots together. `watched` runs a function
/// and stops it when the input ends, because the user has cancelled or the connection is lost.
pub(crate) const HELPERS: &str = r#"
export LC_ALL=C.UTF-8
free() {
  stem=$2 ending= number=1
  if [ "$3" != folder ]; then
    case $2 in
    ?*.tar.*) stem=${2%.tar.*} ending=.tar.${2##*.tar.} ;;
    ?*.*) stem=${2%.*} ending=.${2##*.} ;;
    esac
  fi
  place=${1%/}/$2
  while [ -e "$place" ] || [ -L "$place" ]; do
    number=$((number + 1))
    place="${1%/}/$stem ($number)$ending"
  done
}
watched() {
  exec 3<&0
  "$@" 3<&- &
  work=$!
  (cat <&3; kill $work) >/dev/null 2>&1 &
  watch=$!
  exec 3<&-
  wait $work
  status=$?
  kill $watch 2>/dev/null
  return $status
}
"#;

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
