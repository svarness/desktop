use std::time::Duration;

use anyhow::{Context, Result, ensure};
use desktop::{Button, Desktop, Monitor};
use gtk::{glib, prelude::*};
use tokio::{sync::watch, time::timeout};

use crate::target::Pointer;

#[derive(Default)]
pub struct Observed {
    active: bool,
    focused: bool,
    text: String,
    scroll: f64,
    drag: Option<(f64, f64)>,
    returning: bool,
}

impl Observed {
    fn ready(&self) -> bool {
        self.active && self.focused
    }
}

pub fn observe(
    window: &gtk::Window,
    area: &gtk::DrawingArea,
    entry: &gtk::Entry,
) -> watch::Receiver<Observed> {
    let (tx, rx) = watch::channel(Observed::default());
    let active = tx.clone();
    window.connect_is_active_notify(move |w| active.send_modify(|s| s.active = w.is_active()));
    let focus = gtk::EventControllerFocus::new();
    let enter = tx.clone();
    focus.connect_enter(move |_| enter.send_modify(|s| s.focused = true));
    let leave = tx.clone();
    focus.connect_leave(move |_| leave.send_modify(|s| s.focused = false));
    entry.add_controller(focus);
    let text = tx.clone();
    entry.connect_changed(move |e| text.send_modify(|s| s.text = e.text().to_string()));

    let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let scroll = tx.clone();
    wheel.connect_scroll(move |_, _, dy| {
        scroll.send_modify(|s| s.scroll += dy);
        glib::Propagation::Stop
    });
    area.add_controller(wheel);
    let drag = gtk::GestureDrag::new();
    drag.set_button(1);
    let movement = tx.clone();
    drag.connect_drag_update(move |_, dx, _| {
        if dx < -10.0 {
            movement.send_modify(|s| s.returning = true);
        }
    });
    drag.connect_drag_end(move |_, dx, dy| {
        if dx.abs() > 5.0 {
            tx.send_modify(|s| s.drag = Some((dx, dy)));
        }
    });
    area.add_controller(drag);
    rx
}

const WAIT: Duration = Duration::from_secs(3);
const DISTANCE: f64 = 36.0;

pub async fn verify_release(mut observed: watch::Receiver<Observed>) -> Result<()> {
    let after = timeout(
        WAIT,
        observed.wait_for(|s| s.drag.is_some_and(|(x, _)| x < 0.0)),
    )
    .await
    .context("GTK did not observe release after cancellation")??;
    let (x, y) = after.drag.unwrap();
    ensure!(
        x > -DISTANCE + 3.0 && y.abs() <= 3.0,
        "return drag did not stop early: ({x}, {y})"
    );
    println!("PASS: GTK observed release partway through the return drag ({x:.1}, {y:.1})");
    Ok(())
}

pub async fn verify(
    desktop: &mut Desktop,
    monitor: Monitor,
    start: (usize, usize),
    pointer: &watch::Receiver<Pointer>,
    mut observed: watch::Receiver<Observed>,
) -> Result<()> {
    timeout(WAIT, observed.wait_for(Observed::ready))
        .await
        .context("probe entry did not gain focus")??;
    let mut focus = observed.clone();
    let test = async {
        ensure!(
            observed.borrow().text.is_empty(),
            "probe entry is not empty"
        );
        desktop.type_text("Test7").await?;
        timeout(WAIT, observed.wait_for(|s| s.text == "Test7"))
            .await
            .context("GTK did not receive Test7")??;
        println!("PASS: typed Test7 into the probe entry");
        desktop.key("ctrl+a").await?;
        desktop.type_text("z").await?;
        timeout(WAIT, observed.wait_for(|s| s.text == "z"))
            .await
            .context("Ctrl+A did not select the entire entry for replacement")??;
        println!("PASS: Ctrl+A and replacement left only z in the entry");

        let at_target = || {
            let position = *pointer.borrow();
            matches!(position, Pointer::Clicked) || position.centered()
        };
        ensure!(at_target(), "pointer left target before scrolling");
        let before = observed.borrow().scroll;
        desktop.scroll(1, false).await?;
        timeout(WAIT, observed.wait_for(|s| s.scroll > before))
            .await
            .context("GTK did not observe a downward scroll")??;
        println!("PASS: GTK observed downward scroll");

        ensure!(at_target(), "pointer left target before drag");
        let dx = (DISTANCE * monitor.pixels.0 as f64 / monitor.logical.0 as f64).round() as usize;
        desktop
            .drag(monitor.index, start, (start.0 + dx, start.1), Button::Left)
            .await?;
        let (x, y) = timeout(WAIT, observed.wait_for(|s| s.drag.is_some()))
            .await
            .context("GTK did not observe a completed drag")??
            .drag
            .unwrap();
        ensure!(
            (x - DISTANCE).abs() <= 3.0 && y.abs() <= 3.0,
            "unexpected drag displacement: ({x}, {y})"
        );
        println!("PASS: GTK observed drag and release ({x:.1}, {y:.1})");

        // Cancel only once GTK confirms real motion with the button down, not on a timer.
        ensure!(
            matches!(*pointer.borrow(), Pointer::Over(x, y) if (x - DISTANCE).abs() <= 3.0 && y.abs() <= 3.0),
            "pointer left the drag endpoint"
        );
        let end = (start.0 + dx, start.1);
        tokio::select! {
            motion = observed.wait_for(|s| s.returning) => { motion?; }
            result = desktop.drag(monitor.index, end, start, Button::Left) => {
                result?;
                anyhow::bail!("return drag completed before it could be interrupted");
            }
        }
        ensure!(
            desktop.has_pending_input(),
            "no held button at cancellation"
        );
        Ok(())
    };
    tokio::select! {
        biased;
        _ = focus.wait_for(|s| !s.ready()) => anyhow::bail!("probe lost focus; stopped sending input"),
        result = test => result,
    }
}
