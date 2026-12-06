//! Telnet client with the minimal option negotiation a terminal needs
//! (ECHO, SUPPRESS-GO-AHEAD, TERMINAL-TYPE, NAWS).

use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use super::{finish, set_connected, SharedStatus};
use crate::terminal::{BackendCmd, Feeder, TermSize};
use crate::util::runtime;

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const SE: u8 = 240;

const OPT_ECHO: u8 = 1;
const OPT_SGA: u8 = 3;
const OPT_TTYPE: u8 = 24;
const OPT_NAWS: u8 = 31;

const TTYPE_IS: u8 = 0;
const TTYPE_SEND: u8 = 1;

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Data,
    Iac,
    Will,
    Wont,
    Do,
    Dont,
    Sb,
    SbIac,
}

pub struct TelnetProtocol {
    state: State,
    sb: Vec<u8>,
    remote: [bool; 256],
    local: [bool; 256],
    term_type: String,
    size: (u16, u16),
    pending_cr: bool,
}

impl TelnetProtocol {
    pub fn new(term_type: &str, cols: u16, rows: u16) -> Self {
        TelnetProtocol {
            state: State::Data,
            sb: Vec::new(),
            remote: [false; 256],
            local: [false; 256],
            term_type: term_type.to_ascii_uppercase(),
            size: (cols, rows),
            pending_cr: false,
        }
    }

    fn naws_bytes(&self) -> Vec<u8> {
        let mut out = vec![IAC, SB, OPT_NAWS];
        for v in [self.size.0, self.size.1] {
            for b in v.to_be_bytes() {
                out.push(b);
                if b == IAC {
                    out.push(IAC);
                }
            }
        }
        out.extend_from_slice(&[IAC, SE]);
        out
    }

    /// Process bytes from the server; returns (terminal data, reply to send).
    pub fn receive(&mut self, input: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let mut data = Vec::with_capacity(input.len());
        let mut reply = Vec::new();
        for &b in input {
            match self.state {
                State::Data => {
                    if b == IAC {
                        self.state = State::Iac;
                    } else if self.pending_cr && b == 0 {
                        // CR NUL is a bare carriage return.
                        self.pending_cr = false;
                    } else {
                        self.pending_cr = b == b'\r';
                        data.push(b);
                    }
                }
                State::Iac => {
                    self.state = match b {
                        IAC => {
                            data.push(IAC);
                            State::Data
                        }
                        WILL => State::Will,
                        WONT => State::Wont,
                        DO => State::Do,
                        DONT => State::Dont,
                        SB => {
                            self.sb.clear();
                            State::Sb
                        }
                        _ => State::Data,
                    }
                }
                State::Will => {
                    let accept = matches!(b, OPT_ECHO | OPT_SGA);
                    if accept != self.remote[b as usize] || !accept {
                        if accept {
                            self.remote[b as usize] = true;
                            reply.extend_from_slice(&[IAC, DO, b]);
                        } else {
                            reply.extend_from_slice(&[IAC, DONT, b]);
                        }
                    }
                    self.state = State::Data;
                }
                State::Wont => {
                    if self.remote[b as usize] {
                        self.remote[b as usize] = false;
                        reply.extend_from_slice(&[IAC, DONT, b]);
                    }
                    self.state = State::Data;
                }
                State::Do => {
                    let accept = matches!(b, OPT_TTYPE | OPT_NAWS | OPT_SGA);
                    if accept {
                        if !self.local[b as usize] {
                            self.local[b as usize] = true;
                            reply.extend_from_slice(&[IAC, WILL, b]);
                        }
                        if b == OPT_NAWS {
                            reply.extend(self.naws_bytes());
                        }
                    } else {
                        reply.extend_from_slice(&[IAC, WONT, b]);
                    }
                    self.state = State::Data;
                }
                State::Dont => {
                    if self.local[b as usize] {
                        self.local[b as usize] = false;
                        reply.extend_from_slice(&[IAC, WONT, b]);
                    }
                    self.state = State::Data;
                }
                State::Sb => {
                    if b == IAC {
                        self.state = State::SbIac;
                    } else if self.sb.len() < 4096 {
                        self.sb.push(b);
                    }
                }
                State::SbIac => {
                    if b == SE {
                        if self.sb.first() == Some(&OPT_TTYPE) && self.sb.get(1) == Some(&TTYPE_SEND) {
                            reply.extend_from_slice(&[IAC, SB, OPT_TTYPE, TTYPE_IS]);
                            reply.extend_from_slice(self.term_type.as_bytes());
                            reply.extend_from_slice(&[IAC, SE]);
                        }
                        self.state = State::Data;
                    } else {
                        if b == IAC {
                            self.sb.push(IAC);
                        }
                        self.state = State::Sb;
                    }
                }
            }
        }
        (data, reply)
    }

    /// Encode user input: escape IAC and send Return as CR LF.
    pub fn encode_input(&self, input: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(input.len() + 4);
        for &b in input {
            match b {
                IAC => out.extend_from_slice(&[IAC, IAC]),
                b'\r' => out.extend_from_slice(b"\r\n"),
                _ => out.push(b),
            }
        }
        out
    }

    /// Window size changed; returns the NAWS update to send, if negotiated.
    pub fn resize(&mut self, cols: u16, rows: u16) -> Option<Vec<u8>> {
        self.size = (cols, rows);
        self.local[OPT_NAWS as usize].then(|| self.naws_bytes())
    }
}

pub fn spawn(
    host: String,
    port: u16,
    term_type: String,
    timeout_secs: u64,
    size: TermSize,
    feeder: Feeder,
    status: SharedStatus,
) -> UnboundedSender<BackendCmd> {
    let (tx, rx) = unbounded_channel();
    runtime().spawn(async move {
        let reason = match run(&host, port, &term_type, timeout_secs, size, &feeder, &status, rx).await {
            Ok(reason) => reason,
            Err(e) => format!("{e:#}"),
        };
        finish(&feeder, &status, &reason);
    });
    tx
}

#[allow(clippy::too_many_arguments)]
async fn run(
    host: &str,
    port: u16,
    term_type: &str,
    timeout_secs: u64,
    size: TermSize,
    feeder: &Feeder,
    status: &SharedStatus,
    mut rx: UnboundedReceiver<BackendCmd>,
) -> anyhow::Result<String> {
    feeder.print(&format!("\x1b[2mConnecting to {host}:{port} ...\x1b[0m\r\n"));
    let stream = tokio::time::timeout(
        Duration::from_secs(timeout_secs),
        TcpStream::connect((host, port)),
    )
    .await
    .map_err(|_| anyhow::anyhow!("Network error: connection timed out"))?
    .map_err(|e| anyhow::anyhow!("Network error: {e}"))?;
    let _ = stream.set_nodelay(true);
    set_connected(status);
    let (mut rd, mut wr) = stream.into_split();
    let mut proto = TelnetProtocol::new(term_type, size.cols as u16, size.rows as u16);
    let mut buf = vec![0u8; 32 * 1024];
    loop {
        tokio::select! {
            n = rd.read(&mut buf) => {
                let n = n.map_err(|e| anyhow::anyhow!("Network error: {e}"))?;
                if n == 0 {
                    return Ok("Connection closed by remote host".into());
                }
                let (data, reply) = proto.receive(&buf[..n]);
                feeder.feed(&data);
                if !reply.is_empty() {
                    wr.write_all(&reply).await?;
                }
            }
            cmd = rx.recv() => match cmd {
                Some(BackendCmd::Input(bytes)) => {
                    wr.write_all(&proto.encode_input(&bytes)).await?;
                }
                Some(BackendCmd::Resize { cols, rows, .. }) => {
                    if let Some(update) = proto.resize(cols, rows) {
                        wr.write_all(&update).await?;
                    }
                }
                Some(BackendCmd::Close) | None => return Ok(String::new()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiates_options() {
        let mut p = TelnetProtocol::new("xterm-256color", 80, 24);
        let (data, reply) = p.receive(&[IAC, WILL, OPT_ECHO, b'h', b'i', IAC, DO, OPT_NAWS, IAC, DO, 5]);
        assert_eq!(data, b"hi");
        let mut expected = vec![IAC, DO, OPT_ECHO, IAC, WILL, OPT_NAWS, IAC, SB, OPT_NAWS, 0, 80, 0, 24, IAC, SE];
        expected.extend_from_slice(&[IAC, WONT, 5]);
        assert_eq!(reply, expected);
        // Repeated WILL ECHO must not cause a negotiation loop.
        let (_, reply) = p.receive(&[IAC, WILL, OPT_ECHO]);
        assert!(reply.is_empty());
    }

    #[test]
    fn terminal_type_subnegotiation() {
        let mut p = TelnetProtocol::new("xterm", 80, 24);
        let (_, reply) = p.receive(&[IAC, SB, OPT_TTYPE, TTYPE_SEND, IAC, SE]);
        let mut expected = vec![IAC, SB, OPT_TTYPE, TTYPE_IS];
        expected.extend_from_slice(b"XTERM");
        expected.extend_from_slice(&[IAC, SE]);
        assert_eq!(reply, expected);
    }

    #[test]
    fn escapes_and_newlines() {
        let mut p = TelnetProtocol::new("xterm", 80, 24);
        let (data, _) = p.receive(&[b'a', IAC, IAC, b'b', b'\r', 0, b'c']);
        assert_eq!(data, vec![b'a', IAC, b'b', b'\r', b'c']);
        assert_eq!(p.encode_input(&[b'x', IAC, b'\r']), vec![b'x', IAC, IAC, b'\r', b'\n']);
        assert!(p.resize(100, 30).is_none());
    }
}
