<p align="center"><img src="docs/icon.png" width="160" alt="Galileo for IO icon"></p>
<h1 align="center">Galileo for IO</h1>
<p align="center">A fast native app for setting up IO mice and keyboards. No browser needed.</p>
<p align="center"><b>English</b> · <a href="README.ru.md">Русский</a></p>

![Actuation point settings](docs/travel.png)

The official configurator runs only in Chromium browsers. Galileo does the same everyday job in its own window, written in Rust with [GPUI](https://www.gpui.rs/).

> This is an unofficial project. It is not affiliated with or endorsed by IO.
> The interface is currently in Russian only.

## Download

Get `galileo.exe` from the [latest release](https://github.com/receiver1/galileo-for-io/releases/latest) (64-bit Windows). There is nothing to install, just run it.

The file is not signed, so Windows may show a SmartScreen warning. To continue, choose "More info", then "Run anyway".

## Features

**Mouse**
- DPI stages, polling rate, lift-off distance, debounce, sleep time, Motion Sync and other sensor options
- Button assignment and macros
- Battery level

**Keyboard**
- Key remapping, including the Fn layer
- Actuation point and rapid trigger for magnetic switches
- Key pairs (SOCD), tap and hold, toggle, actions by depth
- Lighting effects, colour, brightness, speed and per-key colours
- Macros and polling rate

**Both**
- Save and load profiles as files
- Devices are detected when you plug them in
- Your own background picture

The sections you see depend on what the model supports.

| Lighting | Mouse |
|---|---|
| ![Keyboard lighting](docs/light.png) | ![Mouse DPI](docs/mouse.png) |

## Supported devices

| | Models |
|---|---|
| Mice | Aurora, Aurora Pro, Ergo Pro, Ergo SE, Nova |
| Type 68 | Magnetic, Magnetic Pro, Pro, SE |
| Type 84 | Type 84, Pro, Magnetic, Magnetic Pro, Magnetic FE, Magnetic Ghost, Magnetic Sakura |
| Type 105 | Magnetic |
| Typex | Typex, Typex Magnetic |

**Only the Aurora Pro and the Type 68 Magnetic have been tested on real hardware.** Support for the other models has not been checked on a device yet. If you have one, please open an issue and tell us how it went.

Not supported: Airox and Custom 68. The Custom 68 is set up with [Vial](https://get.vial.today/).

## How your settings are protected

- Before the first write, the app saves a copy of the device's original settings. The button «Вернуть и записать» (Restore and write) brings them back.
- After every write, it reads the device again and compares the result.
- Firmware updates and calibration are left to the [official site](https://web.io.vision/).

The copies are stored in `%APPDATA%\galileo` on Windows and `~/.config/galileo` on Linux.

You use the app at your own risk.

## Build

You need a recent stable [Rust](https://rustup.rs/) (built with 1.100). On Windows you also need the Visual Studio C++ Build Tools with the Windows SDK.

```sh
git clone https://github.com/receiver1/galileo-for-io
cd galileo-for-io
cargo run --release
```

### Linux

The code is written to support Linux (Wayland and X11), but **it has not been built or run there yet**.

Linux normally does not let ordinary users talk to these devices. Create `/etc/udev/rules.d/60-galileo.rules`:

```
KERNEL=="hidraw*", ATTRS{idVendor}=="3554", TAG+="uaccess"
KERNEL=="hidraw*", ATTRS{idVendor}=="0c45", TAG+="uaccess"
KERNEL=="hidraw*", ATTRS{idVendor}=="05ac", ATTRS{idProduct}=="0256", TAG+="uaccess"
KERNEL=="hidraw*", ATTRS{idVendor}=="05ac", ATTRS{idProduct}=="024f", TAG+="uaccess"
```

Then run `sudo udevadm control --reload && sudo udevadm trigger` and plug the device in again.

## Tests

```sh
cargo test
```

The tests marked `ignored` need a connected device. Some of them write to it and then restore the settings.

## License and credits

The code is under the [MIT license](LICENSE). It does not cover the IO logo or the product images.

The portrait in the icon is from a painting of Galileo Galilei by Justus Sustermans, 1636 ([public domain](https://commons.wikimedia.org/wiki/File:Justus_Sustermans_-_Portrait_of_Galileo_Galilei,_1636.jpg)). The IO name, logo and product images belong to their owners.
