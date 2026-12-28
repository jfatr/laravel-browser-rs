//! How commands reach the browser and how its messages come back. The rest of the engine sees only
//! [`Commands`] and [`Events`].
use std::io::{self, BufRead as _, BufReader, PipeReader, PipeWriter, Write as _};
use std::process::{Child, Command};

/// The way to the browser. Dropping it ends the connection.
pub(super) trait Commands: std::fmt::Debug + Send {
    /// Send messages, in their order.
    fn send(&mut self, messages: Vec<String>) -> io::Result<()>;
}

/// The way back.
pub(super) trait Events: Send {
    /// Wait for the next message. `None` once the connection ended.
    fn next(&mut self) -> Option<Vec<u8>>;
}

/// Start a browser that reads commands from its input and writes to its output, each ended by a zero.
/// It takes the command, which would keep their other ends open.
pub(super) fn pipe(mut command: Command) -> io::Result<(PipeWriter, PipeEvents)> {
    let (input, commands) = io::pipe()?;
    let (events, output) = io::pipe()?;
    let child = command.stdin(input).stdout(output).spawn()?;
    let events = PipeEvents {
        events: Some(BufReader::with_capacity(64 * 1024, events)),
        child,
    };
    Ok((commands, events))
}

impl Commands for PipeWriter {
    fn send(&mut self, messages: Vec<String>) -> io::Result<()> {
        let mut bytes = Vec::new();
        for message in messages {
            bytes.extend(message.into_bytes());
            bytes.push(0);
        }
        self.write_all(&bytes)
    }
}

pub(super) struct PipeEvents {
    events: Option<BufReader<PipeReader>>,
    child: Child,
}

impl Events for PipeEvents {
    fn next(&mut self) -> Option<Vec<u8>> {
        let mut message = Vec::new();
        let length = self.events.as_mut()?.read_until(0, &mut message).ok()?;
        message.pop();
        (length > 0).then_some(message)
    }
}

impl Drop for PipeEvents {
    fn drop(&mut self) {
        // Chrome sees its pipe end and quits; the shell then deletes the profile.
        self.events = None;
        let _ = self.child.wait();
    }
}

#[cfg(feature = "direct-websocket")]
pub(super) use self::socket::websocket;

#[cfg(feature = "direct-websocket")]
mod socket {
    use std::io::{self, Read, Write};
    use std::net::{Shutdown, TcpStream};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::Duration;

    use tungstenite::protocol::{Role, WebSocketConfig};
    use tungstenite::{Message, WebSocket, client::IntoClientRequest as _};

    use super::{Commands, Events};

    /// How long connecting to a browser may take.
    const LIMIT: Duration = Duration::from_secs(10);

    /// Connect to the `ws://` address of a running browser.
    pub(in super::super) fn websocket(endpoint: &str) -> io::Result<(Socket, SocketEvents)> {
        let invalid = |reason: &str| io::Error::new(io::ErrorKind::InvalidInput, reason);
        let request = endpoint
            .into_client_request()
            .map_err(|error| invalid(&error.to_string()))?;
        let address = request.uri();
        if address.scheme_str() != Some("ws") {
            return Err(invalid("its address must begin with ws://"));
        }
        let host = address.host().ok_or_else(|| invalid("it has no host"))?;
        let host = host.trim_matches(['[', ']']);
        let stream = TcpStream::connect((host, address.port_u16().unwrap_or(80)))?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(LIMIT))?;
        // A screenshot is one message, of any size.
        let config = WebSocketConfig::default()
            .max_message_size(None)
            .max_frame_size(None);
        let (mut reader, _) = tungstenite::client::client_with_config(
            request,
            Reader {
                stream,
                is_connected: false,
            },
            Some(config),
        )
        .map_err(|error| io::Error::other(error.to_string()))?;
        let stream = reader.get_mut();
        stream.is_connected = true;
        stream.stream.set_read_timeout(None)?;
        let writer = stream.stream.try_clone()?;
        let writer = WebSocket::from_raw_socket(writer, Role::Client, Some(config));
        let writer = Arc::new(Mutex::new(writer));
        let events = SocketEvents {
            reader,
            writer: Arc::clone(&writer),
        };
        Ok((Socket(writer), events))
    }

    fn send(
        writer: &Mutex<WebSocket<TcpStream>>,
        messages: impl IntoIterator<Item = Message>,
    ) -> io::Result<()> {
        let mut writer = writer.lock().unwrap_or_else(PoisonError::into_inner);
        for message in messages {
            writer.write(message).map_err(io::Error::other)?;
        }
        writer.flush().map_err(io::Error::other)
    }

    #[derive(Debug)]
    pub(in super::super) struct Socket(Arc<Mutex<WebSocket<TcpStream>>>);

    impl Commands for Socket {
        fn send(&mut self, messages: Vec<String>) -> io::Result<()> {
            send(&self.0, messages.into_iter().map(Message::text))
        }
    }

    impl Drop for Socket {
        fn drop(&mut self) {
            let writer = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            // Ends the thread that waits for events too.
            let _ = writer.get_ref().shutdown(Shutdown::Both);
        }
    }

    /// The half that only reads: what the library answers to a ping by itself would mix with the
    /// commands of another thread, so [`SocketEvents`] answers through the writer.
    struct Reader {
        stream: TcpStream,
        is_connected: bool,
    }

    impl Read for Reader {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.stream.read(buffer)
        }
    }

    impl Write for Reader {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.is_connected {
                return Ok(bytes.len());
            }
            self.stream.write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.stream.flush()
        }
    }

    pub(in super::super) struct SocketEvents {
        reader: WebSocket<Reader>,
        writer: Arc<Mutex<WebSocket<TcpStream>>>,
    }

    impl Events for SocketEvents {
        fn next(&mut self) -> Option<Vec<u8>> {
            loop {
                match self.reader.read().ok()? {
                    Message::Text(text) => return Some(text.as_bytes().to_vec()),
                    Message::Ping(data) => send(&self.writer, [Message::Pong(data)]).ok()?,
                    Message::Close(_) => return None,
                    _ => {}
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_ping_is_answered_and_the_end_is_noticed() {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let endpoint = format!("ws://{}/", listener.local_addr().unwrap());
            let browser = std::thread::spawn(move || {
                let mut socket = tungstenite::accept(listener.accept().unwrap().0).unwrap();
                socket.send(Message::Ping("are you there".into())).unwrap();
                socket.send(Message::text(r#"{"id":1}"#)).unwrap();
                [socket.read().unwrap(), socket.read().unwrap()]
            });
            let (mut commands, mut events) = websocket(&endpoint).unwrap();
            assert_eq!(events.next().unwrap(), br#"{"id":1}"#);
            commands.send(vec!["a command".into()]).unwrap();
            assert_eq!(
                browser.join().unwrap(),
                [
                    Message::Pong("are you there".into()),
                    Message::text("a command")
                ]
            );
            assert_eq!(events.next(), None);
        }

        #[test]
        fn only_a_websocket_address_is_taken() {
            assert!(websocket("http://127.0.0.1:1/").is_err());
            assert!(websocket("nonsense").is_err());
        }
    }
}
