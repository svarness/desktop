use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use desktop::{Access, Button, Desktop, Monitor};
use tokio::{
    sync::watch,
    time::{sleep, timeout},
};

use crate::{
    inputs::{self, Observed},
    marker::{Hit, Image},
    target::Pointer,
};

async fn aim(
    desktop: &mut Desktop,
    pointer: &mut watch::Receiver<Pointer>,
) -> Result<(Monitor, Hit)> {
    let monitors: Vec<_> = desktop.monitors().collect();
    for monitor in &monitors {
        println!("{monitor:?}");
    }
    let (monitor, hit) = timeout(Duration::from_secs(10), async {
        loop {
            for monitor in &monitors {
                if let Some(hit) = desktop.inspect(monitor.index, |frame| Image(frame).locate())? {
                    return Ok::<_, anyhow::Error>((*monitor, hit));
                }
            }
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .context("no target visible in 10s; no click sent")??;
    let (x, y) = hit.pixel;
    println!(
        "Monitor {}: pixel {:?} → logical {:?}",
        monitor.index,
        hit.pixel,
        monitor.logical_position(x, y)?
    );
    ensure!(
        !pointer.borrow_and_update().centered(),
        "pointer already centered; cannot verify motion"
    );
    desktop.move_to(monitor.index, x, y).await?;
    let centered = timeout(Duration::from_secs(2), pointer.wait_for(Pointer::centered))
        .await
        .map(|result| result.map(drop));
    match centered {
        Ok(result) => result.context("target closed; no click sent")?,
        Err(_) => bail!(
            "pointer missed the target ({:?}); no click sent",
            *pointer.borrow()
        ),
    }
    sleep(Duration::from_millis(80)).await;
    Ok((monitor, hit))
}

pub async fn run(
    mut pointer: watch::Receiver<Pointer>,
    observed: Option<watch::Receiver<Observed>>,
    stop: impl Future<Output = ()>,
) -> Result<()> {
    tokio::pin!(stop);
    let mut desktop = tokio::select! {
        _ = &mut stop => bail!("cancelled; no click sent"),
        result = Desktop::open(Access { screen: true, pointer: true, keyboard: observed.is_some() }) => result?,
    };
    let revoked = desktop.closed();
    let test = async {
        let (monitor, hit) = aim(&mut desktop, &mut pointer).await?;
        let position = *pointer.borrow();
        ensure!(position.centered(), "pointer moved away; no click sent");
        println!("GTK measured offset {position:?} from center; sending one left click");
        desktop.click(Button::Left).await?;
        timeout(Duration::from_secs(3), async {
            pointer.wait_for(|p| matches!(p, Pointer::Clicked)).await?;
            loop {
                if desktop.inspect(monitor.index, |frame| Image(frame).turned_green(hit))? {
                    return Ok::<_, anyhow::Error>(());
                }
                sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .context("click sent but GTK release and green frame were not both observed")??;
        if let Some(observed) = &observed {
            inputs::verify(&mut desktop, monitor, hit.pixel, &pointer, observed.clone()).await?;
        }
        Ok(())
    };
    let result = tokio::select! {
        biased;
        _ = stop => Err(anyhow::anyhow!("probe cancelled")),
        _ = revoked => Err(anyhow::anyhow!("portal closed during the test")),
        result = test => result,
    };
    desktop.close().await?;
    result?;
    if let Some(observed) = observed {
        inputs::verify_release(observed).await?;
    }
    Ok(())
}
