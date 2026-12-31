# Vitals by Bori3Design

A small PC monitor for a side screen, drawn with plain Win32 and Direct2D.

<img src="docs/landscape.png" width="800" alt="Vitals in landscape, with CPU, GPU, memory, network, storage and top apps">

**Download:** get `VitalsSetup.exe` from the [latest release](https://github.com/09axel10/vitals-by-bori3design/releases/latest).
It isn't code-signed, so Windows may warn about an unknown publisher.

## Looks

Right-click to switch. The Windows colour here is purple; yours will be whatever you picked in Windows.

| | Windows in dark mode | Windows in light mode |
|---|---|---|
| **Windows theme** | <img src="docs/windows-dark.png" width="380" alt="Dark cards with bars and charts in the Windows colour"> | <img src="docs/windows-light.png" width="380" alt="White cards with bars and charts in the Windows colour"> |
| **Full Windows color** | <img src="docs/color-dark.png" width="380" alt="The whole window in a deep shade of the Windows colour"> | <img src="docs/color-light.png" width="380" alt="The whole window in a pale shade of the Windows colour"> |

**Vitals dark**, the picture at the top, stays dark whatever Windows does. These work with any of the three:

| Transparent | Dim, for the night |
|---|---|
| <img src="docs/transparent.png" width="420" alt="A colourful background showing through the window"> | <img src="docs/dim.png" width="420" alt="The window darkened"> |

The layout follows the window's shape, so it also works on a portrait screen:

<img src="docs/portrait.png" width="400" alt="Vitals in portrait, showing CPU, GPU, memory, network and storage">

## Light on resources

Vitals redraws only what changed, and stops drawing while it is covered, minimised or the display
is off. It has no background service and only goes online if you let the installer fetch the optional driver.

## Using it

- Drag to move, drag an edge to resize. The layout follows the window's shape.
- Double-click or F11 fills the screen. Right-click for always on top, Task Manager and Quit.
- Press D, or right-click > Dim, to darken it at night.
- Right-click > Colors: keep the dark look, follow Windows' light or dark mode and accent
  colour, or give the whole window your Windows colour.
- Right-click > Transparent lets what is behind it show through.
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
