//! Local folder ("File") sessions: a file-browser tab on this computer.

use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;

use super::browse::{spawn_session, LinePrompter};
use super::{set_connected, SharedStatus};
use crate::fs::local::{home_dir, LocalFs};
use crate::fs::RemoteFs;
use crate::session::FileParams;
use crate::terminal::{BackendCmd, Feeder};

pub fn spawn(params: FileParams, feeder: Feeder, status: SharedStatus) -> UnboundedSender<BackendCmd> {
    let st = status.clone();
    spawn_session(feeder, status, move |p| run(params, p, st))
}

async fn run(params: FileParams, mut p: LinePrompter, status: SharedStatus) -> anyhow::Result<String> {
    let fs = LocalFs;
    let home = home_dir();
    let wanted = params.path.trim();
    let start = if wanted.is_empty() {
        home.clone()
    } else {
        match fs.canonicalize(&fs.parse_path(wanted, &home)).await {
            Ok(path) => path,
            Err(e) => {
                p.print(&format!("\x1b[33mCannot open {wanted}: {e:#}\x1b[0m\r\n"));
                home.clone()
            }
        }
    };
    set_connected(&status);
    p.print(&format!("\x1b[1;32mBrowsing {}\x1b[0m\r\n", fs.display_path(&start)));
    let fs: Arc<dyn RemoteFs> = Arc::new(fs);
    status.lock().publish_fs(fs, start);
    p.wait_close().await;
    Ok(String::new())
}
