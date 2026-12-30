mod auth;
mod bonjour;
mod bridge;
mod feed;
mod lan;
mod qr;
mod relay;
mod snapshot;
mod ui;
mod upload;
mod wire;

use std::{io, time::Duration};

use bridge::Bridge;
use tokio::{
    io::{AsyncBufReadExt, BufReader, BufWriter},
    time::{sleep_until, Instant},
};

fn main() -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(run());
    // An OS pipe read already in progress can outlive an explicit host.shutdown.
    runtime.shutdown_background();
    result
}

async fn run() -> io::Result<()> {
    let mut stdin = BufReader::new(tokio::io::stdin()).lines();
    // This loop owns stdout. Every producer goes through its serialized outbox.
    let mut stdout = BufWriter::new(tokio::io::stdout());
    let mut bridge = Bridge::default();
    let mut regular = Instant::now();

    loop {
        let next_tick = bridge.next_tick(regular);
        let stop = tokio::select! {
            line = stdin.next_line() => {
                let Some(line) = line? else { break };
                match serde_json::from_str::<wire::Frame>(&line) {
                    Ok(frame) => bridge.host_frame(frame),
                    Err(_) => {
                        eprintln!("手机远控收到无效的宿主 NDJSON 帧");
                        false
                    }
                }
            }
            Some(event) = bridge.relay_events.recv() => {
                bridge.relay_event(event);
                false
            }
            Some(event) = bridge.lan_events.recv() => {
                bridge.relay_event(event);
                false
            }
            Some(result) = bridge.invites.join_next(), if !bridge.invites.is_empty() => {
                bridge.invite_result(matches!(result, Ok(true)));
                false
            }
            Some(result) = bridge.uploads.join_next(), if !bridge.uploads.is_empty() => {
                if let Ok((target, id, result)) = result {
                    bridge.upload_result(target, id, result);
                }
                false
            }
            _ = sleep_until(next_tick) => {
                if Instant::now() >= regular {
                    regular = Instant::now() + Duration::from_secs(1);
                }
                bridge.tick();
                false
            }
        };
        for frame in bridge.outbox.drain(..) {
            wire::write(&mut stdout, &frame).await?;
        }
        if stop {
            break;
        }
    }
    Ok(())
}
