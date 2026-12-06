//! Per-channel tasks: session channel dispatch (shell / exec / sftp),
//! the fake remote-monitoring exec stream and direct-tcpip forwarding.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use russh::server::{ChannelOpenHandle, Msg};
use russh::{Channel, ChannelId, ChannelMsg, ChannelOpenFailure};
use tokio::net::TcpStream;

use crate::AppConfig;

/// Identifies a channel for logging and carries shared config.
#[derive(Clone)]
pub struct ChanCtx {
    pub conn: u64,
    pub chan: ChannelId,
    pub app: Arc<AppConfig>,
    pub user: String,
}

impl ChanCtx {
    pub fn log(&self, msg: impl AsRef<str>) {
        crate::log(format!("[conn {}] [ch {}] {}", self.conn, self.chan, msg.as_ref()));
    }
}

#[derive(Clone, Debug)]
pub struct PtyInfo {
    pub term: String,
    pub cols: u32,
    pub rows: u32,
    pub px_w: u32,
    pub px_h: u32,
}

/// Collects channel requests until the client picks shell, exec or a
/// subsystem, then hands the channel over to the matching implementation.
pub async fn session_channel(mut channel: Channel<Msg>, ctx: ChanCtx) {
    let mut pty: Option<PtyInfo> = None;
    let mut env: Vec<(String, String)> = Vec::new();
    while let Some(msg) = channel.wait().await {
        match msg {
            ChannelMsg::RequestPty {
                term,
                col_width,
                row_height,
                pix_width,
                pix_height,
                ..
            } => {
                pty = Some(PtyInfo {
                    term,
                    cols: col_width,
                    rows: row_height,
                    px_w: pix_width,
                    px_h: pix_height,
                });
            }
            ChannelMsg::WindowChange {
                col_width,
                row_height,
                pix_width,
                pix_height,
            } => {
                if let Some(p) = pty.as_mut() {
                    p.cols = col_width;
                    p.rows = row_height;
                    p.px_w = pix_width;
                    p.px_h = pix_height;
                }
            }
            ChannelMsg::SetEnv {
                variable_name,
                variable_value,
                ..
            } => env.push((variable_name, variable_value)),
            ChannelMsg::RequestShell { .. } => {
                crate::shell::run(channel, ctx, pty, env).await;
                return;
            }
            ChannelMsg::Exec { command, .. } => {
                let command = String::from_utf8_lossy(&command).into_owned();
                run_exec(channel, ctx, command).await;
                return;
            }
            ChannelMsg::RequestSubsystem { name, .. } if name == "sftp" => {
                ctx.log(format!("sftp session started (root {})", ctx.app.root.display()));
                let fs = crate::sftp::SftpFs::new(ctx.clone());
                russh_sftp::server::run(channel.into_stream(), fs).await;
                return;
            }
            ChannelMsg::Close => return,
            _ => {}
        }
    }
}

async fn run_exec(channel: Channel<Msg>, ctx: ChanCtx, command: String) {
    if command.contains("@@HOST") {
        run_monitor(channel, ctx).await;
        return;
    }
    let _ = channel.data_bytes(format!("exec: {command}\n")).await;
    let _ = channel.exit_status(0).await;
    let _ = channel.eof().await;
    let _ = channel.close().await;
    ctx.log("exec finished with exit-status 0");
}

/// Streams a fake Linux /proc snapshot every 2 seconds (the format RustXterm's
/// remote-monitoring loop parses) until the channel is closed.
async fn run_monitor(channel: Channel<Msg>, ctx: ChanCtx) {
    ctx.log("remote-monitoring stream started (one block every 2s)");
    let (mut rd, wr) = channel.split();
    let mut stats = MonitorStats::new(&ctx);
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    let mut blocks = 0u64;
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if wr.data_bytes(stats.next_block()).await.is_err() {
                    break;
                }
                blocks += 1;
            }
            msg = rd.wait() => match msg {
                None | Some(ChannelMsg::Close) => break,
                _ => {}
            },
        }
    }
    ctx.log(format!("remote-monitoring stream stopped after {blocks} blocks"));
}

struct MonitorStats {
    rng: u64,
    user: u64,
    system: u64,
    idle: u64,
    rx: u64,
    tx: u64,
    app: Arc<AppConfig>,
}

impl MonitorStats {
    fn new(ctx: &ChanCtx) -> Self {
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15)
            | 1;
        Self {
            rng: seed,
            user: 120_000,
            system: 40_000,
            idle: 900_000,
            rx: 123_456_789,
            tx: 23_456_789,
            app: ctx.app.clone(),
        }
    }

    fn rand(&mut self, n: u64) -> u64 {
        // xorshift64
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        self.rng % n
    }

    fn next_block(&mut self) -> String {
        self.user += 40 + self.rand(160);
        self.system += 10 + self.rand(60);
        self.idle += 100 + self.rand(200);
        self.rx += 1_000 + self.rand(400_000);
        self.tx += 500 + self.rand(150_000);
        let avail = 2_500_000 + self.rand(3_000_000);
        let uptime = 86_400 + self.app.started.elapsed().as_secs();
        let (user, system, idle, rx, tx) = (self.user, self.system, self.idle, self.rx, self.tx);
        format!(
            "@@HOST\ntest-sshd\n@@CPU\ncpu  {user} 0 {system} {idle} 0 0 0 0 0 0\n@@MEM\nMemTotal:       8000000 kB\nMemAvailable:   {avail} kB\n@@NET\nInter-|   Receive\n face |bytes\n    lo: 1 1 0 0 0 0 0 0 1 1 0 0 0 0 0 0\n  eth0: {rx} 10 0 0 0 0 0 0 {tx} 10 0 0 0 0 0 0\n@@UP\n{uptime}.00 0.00\n@@LOAD\n0.15 0.10 0.05 1/123 4567\n@@USR\n2\n@@DF\n/dev/sda1 100 64 36 64% /\n@@END\n"
        )
    }
}

/// Client-side local port forwarding: connect to the target, then pipe bytes
/// both ways until either side closes.
pub async fn direct_tcpip(
    channel: Channel<Msg>,
    reply: ChannelOpenHandle,
    host: String,
    port: u32,
    ctx: ChanCtx,
) {
    let Ok(port16) = u16::try_from(port) else {
        ctx.log(format!("direct-tcpip: invalid port {port}"));
        reply.reject(ChannelOpenFailure::ConnectFailed).await;
        return;
    };
    let connect = TcpStream::connect((host.as_str(), port16));
    let mut tcp = match tokio::time::timeout(Duration::from_secs(10), connect).await {
        Ok(Ok(tcp)) => tcp,
        Ok(Err(e)) => {
            ctx.log(format!("direct-tcpip: connect to {host}:{port} failed: {e}"));
            reply.reject(ChannelOpenFailure::ConnectFailed).await;
            return;
        }
        Err(_) => {
            ctx.log(format!("direct-tcpip: connect to {host}:{port} timed out"));
            reply.reject(ChannelOpenFailure::ConnectFailed).await;
            return;
        }
    };
    let _ = tcp.set_nodelay(true);
    reply.accept().await;
    ctx.log(format!("direct-tcpip: connected to {host}:{port}"));
    let mut stream = channel.into_stream();
    match tokio::io::copy_bidirectional(&mut stream, &mut tcp).await {
        Ok((up, down)) => ctx.log(format!(
            "direct-tcpip {host}:{port} finished: {up} bytes client->target, {down} bytes target->client"
        )),
        Err(e) => ctx.log(format!("direct-tcpip {host}:{port} ended with error: {e}")),
    }
}
