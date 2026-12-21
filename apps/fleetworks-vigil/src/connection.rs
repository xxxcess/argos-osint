//! One bounded synchronous queue to an asynchronous, user-private stream.
//! Disconnects never replay a pending write or restart an observation session.
use std::os::unix::fs::MetadataExt;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

use anyhow::{ensure, Result};
use fleetworks_contracts::watch::{WindowFrame, WindowReply};
use fleetworks_launch::{bridge_socket, Product};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::time::timeout;

pub struct Connection {
    pub requests: SyncSender<WindowFrame>,
    pub replies: Receiver<Option<(Instant, WindowReply)>>,
}

impl Connection {
    pub fn new(workspace: String) -> Result<Self> {
        let (requests, input) = mpsc::sync_channel(1);
        let (output, replies) = mpsc::sync_channel(1);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        std::thread::Builder::new()
            .name("vigil-session".into())
            .spawn(move || {
                let mut stream = None;
                while let Ok(request) = input.recv() {
                    let reply = runtime.block_on(async {
                        timeout(
                            Duration::from_secs(9),
                            exchange(&workspace, &mut stream, request),
                        )
                        .await
                        .ok()
                        .and_then(Result::ok)
                    });
                    if reply.is_none() {
                        stream = None;
                    }
                    if output
                        .send(reply.map(|value| (Instant::now(), value)))
                        .is_err()
                    {
                        break;
                    }
                }
            })?;
        Ok(Self { requests, replies })
    }
}

async fn exchange(
    workspace: &str,
    stream: &mut Option<UnixStream>,
    request: WindowFrame,
) -> Result<WindowReply> {
    if stream.is_none() {
        let path = bridge_socket(Product::Vigil, workspace)?;
        let owner = path
            .parent()
            .expect("private socket directory")
            .symlink_metadata()?
            .uid();
        let socket = UnixStream::connect(path).await?;
        ensure!(socket.peer_cred()?.uid() == owner);
        *stream = Some(socket);
    }
    let socket = stream.as_mut().expect("connected");
    let data = serde_json::to_vec(&request)?;
    ensure!(data.len() <= 4096);
    socket.write_u32(data.len() as u32).await?;
    socket.write_all(&data).await?;
    let size = socket.read_u32().await? as usize;
    ensure!((1..=5 * 1024 * 1024).contains(&size));
    let mut reply = vec![0; size];
    socket.read_exact(&mut reply).await?;
    Ok(serde_json::from_slice(&reply)?)
}
