use std::time::Duration;

use anyhow::{Context, Result, ensure};
use desktop::{Access, Desktop};
use tokio::time::sleep;
use windows::Win32::{
    Foundation::POINT,
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON},
        WindowsAndMessaging::GetPhysicalCursorPos,
    },
};

fn cursor() -> Result<POINT> {
    let mut point = POINT::default();
    // SAFETY: point is writable, and the key queries have no pointer arguments.
    unsafe {
        GetPhysicalCursorPos(&mut point)?;
        for key in [VK_LBUTTON, VK_MBUTTON, VK_RBUTTON] {
            ensure!(
                GetAsyncKeyState(i32::from(key.0)) >= 0,
                "mouse button held; stopping test"
            );
        }
    }
    Ok(point)
}

async fn check_pointer(desktop: &mut Desktop) -> Result<()> {
    println!("Leave the pointer still. Moving it 32 pixels and back in two seconds.");
    sleep(Duration::from_secs(2)).await;
    let initial = cursor()?;
    let (monitor, x, y) = desktop
        .monitors()
        .find_map(|m| {
            let (left, top) = m.origin?;
            let (x, y) = ((initial.x - left) as usize, (initial.y - top) as usize);
            (x < m.pixels.0 && y < m.pixels.1).then_some((m, x, y))
        })
        .context("pointer is not on a detected monitor")?;
    let next = if x + 32 < monitor.pixels.0 {
        x + 32
    } else {
        x.checked_sub(32).context("display too small")?
    };
    desktop.move_to(monitor.index, next, y).await?;
    sleep(Duration::from_millis(180)).await;
    let moved = cursor()?;
    ensure!(
        moved.y == initial.y && moved.x - initial.x == next as i32 - x as i32,
        "unexpected pointer position; not moving it again"
    );
    desktop.move_to(monitor.index, x, y).await?;
    sleep(Duration::from_millis(80)).await;
    ensure!(
        cursor()? == initial,
        "pointer did not return to its starting pixel"
    );
    println!(
        "PASS: physical pointer coordinates on monitor {}",
        monitor.index
    );
    Ok(())
}

#[tokio::main]
pub async fn run(input: bool) -> Result<()> {
    let mut desktop = Desktop::open(Access {
        screen: true,
        pointer: input,
        keyboard: false,
    })
    .await?;
    let result = async {
        for monitor in desktop.monitors() {
            let bytes = desktop.screenshot(monitor.index)?;
            let png = png::Decoder::new(std::io::Cursor::new(bytes)).read_info()?;
            let info = png.info();
            ensure!(
                (info.width as usize, info.height as usize) == monitor.pixels,
                "PNG dimensions do not match the monitor"
            );
            println!("PASS: captured {monitor:?} in memory");
        }
        if input {
            check_pointer(&mut desktop).await?;
        }
        Ok(())
    }
    .await;
    desktop.close().await?;
    result
}
