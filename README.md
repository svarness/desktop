# desktop

[![CI](https://github.com/svarness/desktop/actions/workflows/ci.yml/badge.svg)](https://github.com/svarness/desktop/actions/workflows/ci.yml) · [MIT licence](LICENSE) · [Releases](https://github.com/svarness/desktop/releases)

Rust library and CLI for desktop automation on Linux (Wayland) and Windows (experimental). Both builds use the same commands and newline-delimited JSON protocol. No daemon, API keys or browser required.

## Download

Get the x86-64 archive for your OS and `SHA256SUMS` from [the latest release](https://github.com/svarness/desktop/releases/latest). Compare the archive digest with the matching line before extracting. Use `sha256sum` on Linux or `Get-FileHash -Algorithm SHA256` in PowerShell.

For releases after v0.2.0, verify the archive and its `.cdx.json` dependency inventory against the build provenance before running either binary. See [security, verification and private reporting](SECURITY.md).

- Linux: extract the `.tar.gz` and run `./desktop --version`. The CLI needs a Wayland session, the XDG portals, PipeWire and GStreamer with the plugins listed below. The optional probe also needs GTK4.
- Windows (experimental): extract the `.zip` and run `.\desktop.exe --version` in PowerShell. See the Windows requirements below.

## Build and check from source

Cargo selects the [platform backend](src/platform/mod.rs) at compile time. The [public Rust API](src/lib.rs) and [CLI and JSON actions](src/protocol.rs) are shared. Use stable Rust.

### Linux

Tested on KDE Plasma with the XDG ScreenCast and RemoteDesktop portals and PipeWire.

Requires Rust, pkg-config, GStreamer development files and the `pipewiresrc`, `videoconvert` and `appsink` plugins. The GTK4 test window is a development dependency, not part of the CLI.

```sh
cargo build --locked
cargo test --locked --all-targets
cargo run --locked --example probe
```

Move the probe onto a monitor, start the test and approve the KDE prompt. Leave the pointer still. The probe clicks once only after GTK reports the pointer within three logical units of the target centre. It checks for a release event and a green square in the captured frame.

Run `cargo run --locked --example probe -- --input` to also test the keyboard, scrolling and dragging. Start the input test and approve the prompt. Leave the mouse and keyboard alone until the window closes. The probe checks that its focused field receives `Test7`, that Ctrl+A followed by `z` replaces the text, and that GTK reports a downward scroll and a completed drag on the square. A second drag is cancelled after GTK observes movement. The session closes and the probe checks for a release before the drag reaches its destination.

After building the CLI, run `python tests/portal.py -v` for isolated cancellation, revocation and lost-reply tests. These use PyGObject, dbus-daemon and the XDG portal interface XML files on a private bus, not your desktop.

### Windows (experimental)

Use Windows 10 version 2004 or later, Direct3D feature level 11.0 or higher and an interactive desktop. To build from source, install Rust with the MSVC toolchain, Visual Studio C++ Build Tools and the Windows SDK. Linux dependencies are not used.

```powershell
cargo build --locked --bin desktop --example probe
cargo test --locked --all-targets
.\target\debug\desktop.exe monitors
.\target\debug\examples\probe.exe
```

If you downloaded the Windows release, run `.\probe.exe` in the extracted folder. It captures each monitor into memory and checks PNG dimensions. Run `.\probe.exe --input` to also move the pointer 32 pixels and back. It sends no clicks or keys.

Windows Graphics Capture targets all active monitors without the Linux portal picker. Windows may show a capture border. The helper uses physical pixels for both logical and captured sizes and stops on a detected display layout change. SendInput cannot control higher-privilege applications or the secure desktop. Only give trusted clients access to the helper.

## CLI

```sh
./target/debug/desktop --help
./target/debug/desktop monitors
./target/debug/desktop screenshot capture.png --monitor 0
```

Each command opens its own session. `monitors` and `screenshot` request screen access only. Screenshots are cursor-free PNGs written to new files only. Monitor indices start at zero and refer to the current selection sorted by logical origin (x, then y). Select the same displays each time or use `serve` to keep the selection fixed. When sharing multiple monitors, specify `--monitor` for all coordinates and screenshots.

Coordinates start at the top left of the selected screenshot, in pixels. Do not add the monitor origin or apply scaling yourself. A click moves the pointer before pressing the button. These commands send real input:

```sh
./target/debug/desktop move 300 200 --monitor 0
./target/debug/desktop click 300 200 --monitor 0 --button right
./target/debug/desktop drag 300 200 500 200 --monitor 0
./target/debug/desktop scroll -2
./target/debug/desktop key ctrl+shift+a
./target/debug/desktop type 'Hello!'
```

Scroll acts at the current pointer. Positive steps go down, or right with `--horizontal`. Keys and text go to the focused window. Text uses US keyboard positions with Caps Lock off; printable ASCII, tab and newline are supported. The entire string is validated before typing.

## Persistent session

`desktop serve` opens a read-only screen session. Add `--pointer` or `--keyboard` to enable those devices. Send one JSON object per line; each line gets a result or error. Close stdin to finish queued requests and end the session.

- Each UTF-8 JSON line can contain up to 64 KiB excluding LF or CRLF. Invalid actions retain their request ID. Malformed JSON and oversized lines get a null ID. The next line is processed normally.
- On Linux, SIGINT, SIGTERM and SIGHUP interrupt input and attempt to release held keys and buttons before closing. Portal revocation ends the helper.
- On Windows, use EOF for normal shutdown or a console Ctrl+C or Ctrl+Break to interrupt. Forced termination (including Node's `child.kill('SIGINT')` on Windows) can skip cleanup.
- A portal input reply times out after two seconds. Delivery may already have occurred; do not blindly retry clicks, shortcuts or typing. A failed release stops the helper so cleanup can retry it.

```sh
./target/debug/desktop serve <<'JSON'
{"id":1,"op":"monitors"}
{"id":2,"op":"screenshot","monitor":0,"path":"before.png"}
JSON
```

The input operations use the same names as the CLI. For example, with `serve --pointer --keyboard`:

```jsonl
{"id":3,"op":"move","monitor":0,"x":300,"y":200}
{"id":4,"op":"click","monitor":0,"x":300,"y":200,"button":"left"}
{"id":5,"op":"drag","monitor":0,"x":300,"y":200,"to_x":500,"to_y":200}
{"id":6,"op":"scroll","steps":-2,"horizontal":false}
{"id":7,"op":"key","chord":"ctrl+a"}
{"id":8,"op":"type","text":"Hello!"}
```

An input result confirms submission to the OS, not the application's response. Screenshots use the latest frame; allow the application to redraw before checking the result. For an in-memory Rust example, see [the probe](examples/probe/portal.rs).
