use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use ashpd::desktop::{
    PersistMode, Session,
    remote_desktop::{DeviceType, KeyState, RemoteDesktop, SelectDevicesOptions},
    screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType},
};
use tokio::{
    sync::watch,
    time::{sleep, timeout},
};

use crate::{capture::Capture, marker::Hit, target::Pointer};

type RemoteSession = Session<RemoteDesktop>;
const BTN_LEFT: i32 = 0x110;

async fn aim(
    remote: &RemoteDesktop,
    session: &RemoteSession,
    pointer: &mut watch::Receiver<Pointer>,
) -> Result<(Capture, Hit)> {
    let cast = Screencast::new().await?;
    remote
        .select_devices(
            session,
            SelectDevicesOptions::default()
                .set_devices(DeviceType::POINTER)
                .set_persist_mode(PersistMode::DoNot),
        )
        .await?
        .response()?;
    cast.select_sources(
        session,
        SelectSourcesOptions::default()
            .set_sources(SourceType::MONITOR)
            .set_multiple(true)
            .set_cursor_mode(CursorMode::HIDDEN),
    )
    .await?
    .response()?;
    let grant = remote
        .start(session, None, Default::default())
        .await?
        .response()?;
    ensure!(
        grant.devices().contains(DeviceType::POINTER),
        "pointer access not granted"
    );
    ensure!(!grant.streams().is_empty(), "no monitor stream granted");

    let mut feeds = Vec::new();
    for stream in grant.streams() {
        let node = stream.pipe_wire_node_id();
        let size = stream
            .size()
            .context("no logical size for monitor stream")?;
        println!(
            "Stream {node}: origin {:?}, logical {size:?}",
            stream.position()
        );
        let fd = cast
            .open_pipe_wire_remote(session, Default::default())
            .await?;
        feeds.push((node, size, Capture::open(stream, fd)?, false));
    }
    let (index, hit) = timeout(Duration::from_secs(10), async {
        loop {
            for (index, (node, _, feed, seen)) in feeds.iter_mut().enumerate() {
                let result = feed.poll(|frame| {
                    if !*seen {
                        println!(
                            "Stream {node}: captured {} × {} px",
                            frame.width, frame.height
                        );
                        *seen = true;
                    }
                    frame.locate()
                })?;
                if let Some(Some(hit)) = result {
                    return Ok::<_, anyhow::Error>((index, hit));
                }
            }
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .context("no visible target in the granted streams within 10s; no click sent")??;
    let (node, size, feed, _) = feeds.swap_remove(index);
    drop(feeds);
    let (x, y) = hit.logical(size)?;
    println!(
        "Stream {node}: pixel {:?} → logical ({x:.2}, {y:.2})",
        hit.pixel
    );
    ensure!(
        !pointer.borrow_and_update().centered(),
        "pointer already centered; cannot verify motion"
    );
    remote
        .notify_pointer_motion_absolute(session, node, x, y, Default::default())
        .await?;
    match timeout(Duration::from_secs(2), pointer.wait_for(Pointer::centered))
        .await
        .map(|result| result.map(drop))
    {
        Ok(result) => result.context("target closed; no click sent")?,
        Err(_) => bail!(
            "pointer missed the target ({:?}); no click sent",
            *pointer.borrow()
        ),
    }
    sleep(Duration::from_millis(80)).await;
    Ok((feed, hit))
}

async fn click_and_verify(
    remote: &RemoteDesktop,
    session: &RemoteSession,
    pointer: &mut watch::Receiver<Pointer>,
    feed: Capture,
    hit: Hit,
) -> Result<()> {
    let position = *pointer.borrow();
    ensure!(position.centered(), "pointer moved away; no click sent");
    println!("GTK measured offset {position:?} from center; sending one left click");
    // Always attempt release, even if the press reply failed or cancellation arrived.
    let press = remote
        .notify_pointer_button(session, BTN_LEFT, KeyState::Pressed, Default::default())
        .await;
    remote
        .notify_pointer_button(session, BTN_LEFT, KeyState::Released, Default::default())
        .await
        .context("failed to release left button")?;
    press.context("failed to press left button")?;
    timeout(Duration::from_secs(3), async {
        pointer.wait_for(|p| matches!(p, Pointer::Clicked)).await?;
        loop {
            if feed.poll(|frame| frame.turned_green(hit))? == Some(true) {
                return Ok::<_, anyhow::Error>(());
            }
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .context("click sent but GTK release and green frame were not both observed")?
}

pub async fn run(
    mut pointer: watch::Receiver<Pointer>,
    stop: impl Future<Output = ()>,
) -> Result<()> {
    let remote = RemoteDesktop::new().await?;
    let session = remote.create_session(Default::default()).await?;
    let result = async {
        let (feed, hit) = tokio::select! {
            biased;
            _ = stop => bail!("cancelled; no click sent"),
            result = aim(&remote, &session, &mut pointer) => result?,
        };
        click_and_verify(&remote, &session, &mut pointer, feed, hit).await
    }
    .await;
    let closed = session.close().await;
    result?;
    closed.context("closing portal session")
}
