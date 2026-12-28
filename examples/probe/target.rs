use std::{cell::Cell, rc::Rc};

use anyhow::{Result, bail};
use gtk::{glib, prelude::*};
use tokio::sync::{oneshot, watch};

use crate::{inputs, portal};

#[derive(Clone, Copy, Debug)]
pub enum Pointer {
    Outside,
    Over(f64, f64),
    Clicked,
}

impl Pointer {
    pub fn centered(&self) -> bool {
        matches!(*self, Self::Over(dx, dy) if dx.abs() <= 3.0 && dy.abs() <= 3.0)
    }
}

fn marker(pointer: watch::Sender<Pointer>, entry: Option<gtk::Entry>) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder()
        .content_width(160)
        .content_height(160)
        .build();
    let clicked = Rc::new(Cell::new(false));
    let green = clicked.clone();
    area.set_draw_func(move |_, cr, width, height| {
        cr.translate(f64::from(width / 2), f64::from(height / 2));
        cr.set_source_rgb(0.0, 0.9, 1.0);
        cr.rectangle(-60.0, -60.0, 120.0, 120.0);
        cr.fill().unwrap();
        if green.get() {
            cr.set_source_rgb(0.0, 0.95, 0.25);
        } else {
            cr.set_source_rgb(1.0, 0.0, 0.8);
        }
        cr.rectangle(-32.0, -32.0, 64.0, 64.0);
        cr.fill().unwrap();
    });

    let motion = gtk::EventControllerMotion::new();
    let moved = pointer.clone();
    let report = move |event: &gtk::EventControllerMotion, x: f64, y: f64| {
        let widget = event.widget().unwrap();
        moved.send_replace(Pointer::Over(
            x - f64::from(widget.width() / 2),
            y - f64::from(widget.height() / 2),
        ));
    };
    motion.connect_enter(report.clone());
    motion.connect_motion(report);
    let left = pointer.clone();
    motion.connect_leave(move |_| {
        left.send_replace(Pointer::Outside);
    });
    area.add_controller(motion);

    let click = gtk::GestureClick::new();
    click.set_button(1);
    click.connect_released(move |gesture, _, x, y| {
        let widget = gesture.widget().unwrap();
        let position = Pointer::Over(
            x - f64::from(widget.width() / 2),
            y - f64::from(widget.height() / 2),
        );
        if position.centered() {
            if let Some(entry) = &entry {
                entry.grab_focus();
            }
            clicked.set(true);
            pointer.send_replace(Pointer::Clicked);
            widget.queue_draw();
        }
    });
    area.add_controller(click);
    area
}

pub fn run(test_input: bool) -> Result<()> {
    gtk::init()?;
    let runtime = tokio::runtime::Runtime::new()?;
    let (pointer, position) = watch::channel(Pointer::Outside);
    let (start, started) = oneshot::channel();
    let (cancel, cancelled) = oneshot::channel();
    let window = gtk::Window::builder()
        .title("Desktop • Wayland probe")
        .resizable(false)
        .build();
    let layout = gtk::Box::new(gtk::Orientation::Vertical, 10);
    layout.set_margin_top(20);
    layout.set_margin_bottom(20);
    layout.set_margin_start(24);
    layout.set_margin_end(24);
    let label = gtk::Label::new(Some(
        "Move this window to the display to test.\nThe probe will move the pointer and click the pink square once.",
    ));
    label.set_justify(gtk::Justification::Center);
    layout.append(&label);
    let entry = test_input.then(gtk::Entry::new);
    let area = marker(pointer, entry.clone());
    layout.append(&area);
    let observed = entry.map(|entry| {
        label.set_text("This test clicks, scrolls, drags and interrupts a return drag.\nIt types Test7, presses Ctrl+A and types z in the field below.");
        entry.set_placeholder_text(Some("Keep this window focused during the test"));
        layout.append(&entry);
        inputs::observe(&window, &area, &entry)
    });
    let button = gtk::Button::with_label(if test_input {
        "Start input test"
    } else {
        "Start portal test"
    });
    let start = Cell::new(Some(start));
    button.connect_clicked(move |button| {
        button.set_sensitive(false);
        button.set_label("Testing… Close this window to cancel");
        label.set_text("Approve the KDE prompt for this display.\nKeep the square visible and leave the mouse and keyboard alone.");
        if let Some(tx) = start.take() { let _ = tx.send(()); }
    });
    layout.append(&button);
    window.set_child(Some(&layout));
    let cancel = Cell::new(Some(cancel));
    window.connect_close_request(move |_| {
        if let Some(tx) = cancel.take() {
            let _ = tx.send(());
        }
        glib::Propagation::Proceed
    });
    window.present();
    let task = runtime.spawn(async move {
        let stop = async {
            tokio::select! { _ = cancelled => (), _ = tokio::signal::ctrl_c() => () }
        };
        tokio::pin!(stop);
        tokio::select! {
            _ = &mut stop => bail!("cancelled before portal request"),
            result = started => result?,
        }
        portal::run(position, observed, stop).await
    });
    glib::MainContext::default().block_on(task)??;
    println!(
        "PASS: GTK received the click, the captured target turned green and the portal session closed."
    );
    Ok(())
}
