//! Serial-port sessions (COM ports on Windows, `/dev/tty*` on Linux and macOS).

use std::collections::VecDeque;
use std::io::{ErrorKind, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use tokio::sync::mpsc::error::TryRecvError;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use super::{finish, set_connected, SharedStatus};
use crate::session::{FlowControl, Parity, SerialParams};
use crate::terminal::{BackendCmd, Feeder};

/// Read/write timeout of the port: how quickly both threads notice a stop request.
const IO_TIMEOUT: Duration = Duration::from_millis(50);
/// Pause between write attempts while flow control holds the line.
const RETRY_DELAY: Duration = Duration::from_millis(5);
/// Attempts (and the pause between them) to open a port that is still busy,
/// e.g. held by the previous run of a restarted session.
const OPEN_ATTEMPTS: u32 = 10;
const OPEN_RETRY_DELAY: Duration = Duration::from_millis(100);

/// The writer's handle. Taking it out (leaving `None`) releases it and tells
/// the writer thread to exit.
type SharedPort = Arc<Mutex<Option<Box<dyn serialport::SerialPort>>>>;

pub fn available_ports() -> Vec<String> {
    serialport::available_ports()
        .map(|ports| ports.into_iter().map(|p| p.port_name).collect())
        .unwrap_or_default()
}

pub fn spawn(
    params: SerialParams,
    feeder: Feeder,
    status: SharedStatus,
) -> anyhow::Result<UnboundedSender<BackendCmd>> {
    let data_bits = match params.data_bits {
        5 => serialport::DataBits::Five,
        6 => serialport::DataBits::Six,
        7 => serialport::DataBits::Seven,
        _ => serialport::DataBits::Eight,
    };
    let parity = match params.parity {
        Parity::None => serialport::Parity::None,
        Parity::Odd => serialport::Parity::Odd,
        Parity::Even => serialport::Parity::Even,
    };
    let stop_bits = if params.stop_bits == 2 {
        serialport::StopBits::Two
    } else {
        serialport::StopBits::One
    };
    let flow = match params.flow_control {
        FlowControl::None => serialport::FlowControl::None,
        FlowControl::Software => serialport::FlowControl::Software,
        FlowControl::Hardware => serialport::FlowControl::Hardware,
    };
    let builder = serialport::new(&params.port, params.baud)
        .data_bits(data_bits)
        .parity(parity)
        .stop_bits(stop_bits)
        .flow_control(flow)
        .timeout(IO_TIMEOUT);
    let port = open_port(builder, &params.port)?;
    let mut reader = port.try_clone()?;
    let port: SharedPort = Arc::new(Mutex::new(Some(port)));
    set_connected(&status);
    feeder.print(&format!(
        "\x1b[2mConnected to {} at {} baud ({}{}{}). Press keys to send data.\x1b[0m\r\n",
        params.port,
        params.baud,
        params.data_bits,
        match params.parity {
            Parity::None => 'N',
            Parity::Odd => 'O',
            Parity::Even => 'E',
        },
        params.stop_bits
    ));

    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = unbounded_channel::<BackendCmd>();

    // Start the writer first: should the reader fail to spawn, dropping `tx`
    // makes the writer exit and release its handle.
    let writer = Writer {
        port: port.clone(),
        stop: stop.clone(),
        rx,
        backlog: VecDeque::new(),
    };
    {
        let feeder = feeder.clone();
        let local_echo = params.local_echo;
        std::thread::Builder::new()
            .name("serial-writer".into())
            .spawn(move || writer.run(&feeder, local_echo))?;
    }

    std::thread::Builder::new()
        .name("serial-reader".into())
        .spawn(move || {
            let mut buf = vec![0u8; 4096];
            let reason = loop {
                if stop.load(Ordering::Relaxed) {
                    break String::new();
                }
                match reader.read(&mut buf) {
                    Ok(0) => std::thread::sleep(RETRY_DELAY),
                    Ok(n) => feeder.feed(&buf[..n]),
                    Err(e) if is_transient(&e) => {
                        // A plain read timeout carries no OS error code; an OS-level
                        // one may repeat instantly, so don't spin on it.
                        if e.raw_os_error().is_some() {
                            std::thread::sleep(RETRY_DELAY);
                        }
                    }
                    Err(e) => break format!("Serial port error: {e}"),
                }
            };
            // Windows opens COM ports exclusively: release both handles before
            // announcing the end so that a restart can reopen the port.
            stop.store(true, Ordering::Relaxed);
            drop(port.lock().take());
            drop(reader);
            finish(&feeder, &status, &reason);
        })?;

    Ok(tx)
}

/// Open the port, retrying for about a second while it exists but is busy: a
/// session that is being restarted releases its handles asynchronously, and
/// Windows opens COM ports exclusively.
fn open_port(
    builder: serialport::SerialPortBuilder,
    name: &str,
) -> anyhow::Result<Box<dyn serialport::SerialPort>> {
    // Checked once, on the first "busy-looking" failure.
    let mut busy = None;
    let mut attempt = 1;
    loop {
        let err = match builder.clone().open() {
            Ok(port) => return Ok(port),
            Err(e) => e,
        };
        let is_busy = *busy.get_or_insert_with(|| looks_busy(&err, name));
        if !is_busy {
            anyhow::bail!("cannot open {name}: {err}");
        }
        if attempt >= OPEN_ATTEMPTS {
            anyhow::bail!("cannot open {name}: {err} (is it in use by another program?)");
        }
        attempt += 1;
        std::thread::sleep(OPEN_RETRY_DELAY);
    }
}

/// Whether an open failure means "in use" rather than "no such port". On
/// Windows, serialport reports both access denied and file not found as
/// `NoDevice`, so also check that the port is actually present.
fn looks_busy(err: &serialport::Error, name: &str) -> bool {
    use serialport::ErrorKind as K;
    let busy_kind = matches!(
        err.kind(),
        K::NoDevice | K::Io(ErrorKind::PermissionDenied) | K::Io(ErrorKind::ResourceBusy)
    );
    let name = name.trim();
    let name = name.strip_prefix(r"\\.\").unwrap_or(name);
    busy_kind && available_ports().iter().any(|p| p.eq_ignore_ascii_case(name))
}

fn is_transient(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        ErrorKind::TimedOut | ErrorKind::Interrupted | ErrorKind::WouldBlock
    )
}

struct Writer {
    port: SharedPort,
    stop: Arc<AtomicBool>,
    rx: UnboundedReceiver<BackendCmd>,
    /// Input received while a write was stalled by flow control.
    backlog: VecDeque<Vec<u8>>,
}

impl Writer {
    fn run(mut self, feeder: &Feeder, local_echo: bool) {
        while let Some(bytes) = self.next_input() {
            if local_echo {
                feeder.feed(&bytes);
            }
            match self.send(&bytes) {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => {
                    feeder.print(&format!("\x1b[31mSerial write error: {e}\x1b[0m\r\n"));
                    break;
                }
            }
        }
        self.stop.store(true, Ordering::Relaxed);
        drop(self.port.lock().take());
    }

    /// The next chunk to send, or `None` once the session is over.
    fn next_input(&mut self) -> Option<Vec<u8>> {
        let bytes = loop {
            if let Some(bytes) = self.backlog.pop_front() {
                break bytes;
            }
            match self.rx.blocking_recv()? {
                BackendCmd::Input(bytes) => break bytes,
                BackendCmd::Resize { .. } => {}
                BackendCmd::Close => return None,
            }
        };
        let over = self.stop.load(Ordering::Relaxed) || self.port.lock().is_none();
        (!over).then_some(bytes)
    }

    /// Whether the session is stopping. Also watches the channel, so closing the
    /// tab interrupts a write stalled by flow control; input arriving meanwhile
    /// is queued in order.
    fn cancelled(&mut self) -> bool {
        while !self.stop.load(Ordering::Relaxed) {
            match self.rx.try_recv() {
                Ok(BackendCmd::Input(bytes)) => self.backlog.push_back(bytes),
                Ok(BackendCmd::Resize { .. }) => {}
                Ok(BackendCmd::Close) | Err(TryRecvError::Disconnected) => {
                    self.stop.store(true, Ordering::Relaxed)
                }
                Err(TryRecvError::Empty) => return false,
            }
        }
        true
    }

    /// Runs `f` on the port, or returns `None` if it has been released.
    fn with_port<T>(
        &self,
        f: impl FnOnce(&mut dyn serialport::SerialPort) -> std::io::Result<T>,
    ) -> Option<std::io::Result<T>> {
        self.port.lock().as_mut().map(|port| f(port.as_mut()))
    }

    /// Write all of `data`, waiting out flow-control pauses (each attempt gives
    /// up after `IO_TIMEOUT`). `Ok(false)` means the session is stopping.
    fn send(&mut self, mut data: &[u8]) -> std::io::Result<bool> {
        while !data.is_empty() {
            if self.cancelled() {
                return Ok(false);
            }
            match self.with_port(|port| port.write(data)) {
                None => return Ok(false),
                Some(Ok(0)) => std::thread::sleep(RETRY_DELAY),
                Some(Ok(n)) => data = &data[n.min(data.len())..],
                Some(Err(e)) if is_transient(&e) => std::thread::sleep(RETRY_DELAY),
                Some(Err(e)) => return Err(e),
            }
        }
        loop {
            if self.cancelled() {
                return Ok(false);
            }
            match self.with_port(|port| port.flush()) {
                None => return Ok(false),
                Some(Ok(())) => return Ok(true),
                Some(Err(e)) if is_transient(&e) => std::thread::sleep(RETRY_DELAY),
                Some(Err(e)) => return Err(e),
            }
        }
    }
}
