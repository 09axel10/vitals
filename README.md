# Vitals by Bori3Design

A small PC monitor for a side screen, drawn with plain Win32 and Direct2D.

<img src="docs/landscape.png" width="800" alt="Vitals in landscape, with CPU, GPU, memory, network, storage and top apps">

The layout follows the window's shape, so it also works on a portrait screen:

<img src="docs/portrait.png" width="400" alt="Vitals in portrait, showing CPU, GPU, memory, network and storage">

**Download:** get `VitalsSetup.exe` from the [latest release](https://github.com/09axel10/vitals-by-bori3design/releases/latest).
It isn't code-signed, so Windows may warn about an unknown publisher.

- Drag to move, drag an edge to resize. The layout follows the window's shape.
- Double-click or F11 fills the screen. Right-click for always on top, Task Manager and Quit.
- Press D, or right-click > Dim, to darken it at night.
- "Max" is the highest temperature since Vitals started. Memory and drive bars turn
  yellow, then red, when nearly full.
- CPU temperature and power need the PawnIO driver and admin rights. Decline the
  prompt, or start with `--no-admin`, to run without them.
- The window position is saved in `vitals.ini` next to the exe.

- `VitalsSetup.exe` installs it on any 64-bit Windows 10 or 11 PC and starts it at
  sign-in without a prompt. Remove it in Settings > Apps.

`build-installer.ps1` rebuilds both exes. Build with `cargo build --release`. If the folder path is very long, set
`CARGO_TARGET_DIR` to a short one.

CPU temperature works on AMD Ryzen and Intel. NVIDIA cards are read through NVIDIA's
library, AMD and Intel graphics through Windows (`--windows-gpu` forces that route).

## License

Vitals by Bori3Design is under the [MIT license](LICENSE). The exception is `assets/*.bin`, which are from
[PawnIO.Modules](https://github.com/namazso/PawnIO.Modules) 0.2.12 and keep their own
[LGPL-2.1 license](assets/PawnIO.Modules.LICENSE.txt).
