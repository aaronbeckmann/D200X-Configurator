# D200X Configurator

Open firmware and desktop software for the **Ulanzi D200X** stream deck. The deck runs **deckd**, a replacement for Ulanzi's app, and keeps its whole configuration on the device. The **D200X Configurator** is where you design pages, keys and knobs. The **d200x-agent** runs on the PC and handles everything that needs the PC or the network: Home Assistant, OBS, Spotify, Discord, media and system actions, and live states shown on the keys.

![The D200X Configurator with a demo layout: the deck preview in the middle, pages on the left, the key inspector on the right and the action library below](docs/images/configurator.png)

> **Hardware revision matters.** deckd runs on the D200X **hardware revision 02** (SigmaStar SSD210; the serial number starts with `02`). It does not run on the Rockchip RK3308 boards of the original D200. The USB protocol is the same on both, so the host tools work with either.
>
> Flashing replaces the app partition only. Holding the reset key while powering on always restores the factory firmware. This project is not affiliated with Ulanzi; you use it at your own risk.

## What you get

- **Works without the PC.** Key combinations, typed text, macros, page changes, knobs and the side buttons run on the deck itself. The PC agent is only needed for actions that touch the PC or the network.
- **Keys that show state.** A key follows a state, for example a light, a sensor or an OBS recording, and switches its icon, colour and label by rules (`on`, `>20`, `18..22`, `~text`, `*`). It can draw a progress ring or fill, show values in its label (`{ha:sensor.temp|1} °C`), and set a background for the whole deck.
- **Knobs** with press, left and right actions and a slider indicator, for example brightness or volume.
- **Pages** with side-button navigation, and pages that open automatically when a given program is in the foreground.
- **Home Assistant, OBS, Spotify, Discord, media and system** plugins in the agent, plus an action library in the configurator for adding keys quickly. Icons come from Material Design Icons.
- **Dimming and screen-off timers.** Per key, you can choose that a state change from outside, such as an alarm, wakes the deck.
- **Full-screen effects, images and animations** on key presses.
- **Optional ESP32 bridge:** a small Wi-Fi board inside the deck that runs the network plugins without the PC. See [ESP32 bridge](#esp32-bridge-optional).
- **AI assistant access:** the configurator includes an MCP server, so an assistant such as Claude Code can read and change your layout while you watch. See [Editing with an AI assistant](#editing-with-an-ai-assistant).

## Install

### Windows app

Download `D200X-Configurator-<version>-setup.exe` from the [latest release](https://github.com/aaronbeckmann/D200X-Configurator/releases/latest) and run it. It installs for your user only (no admin rights) and adds Start menu and desktop shortcuts. Your settings live in `%APPDATA%\d200x` and are kept when you update or uninstall.

The installer isn't code-signed, so Windows SmartScreen may warn you. Click **More info → Run anyway**.

The installer contains:
- **D200X Configurator:** the desktop app.
- **d200x-agent:** the PC agent. Start it from the configurator, or tick **start at sign-in** there.
- **d200x-tool:** a command-line tool for the deck (device info, config, icons, log, reboot).
- **deckd firmware** for the deck, built from the same version.

The AgentDeck tiles also need [Node.js](https://nodejs.org/).

### Firmware on the deck

The installer includes the deckd firmware that matches its version. Installing it needs ADB from the Android platform tools (`winget install Google.PlatformTools`).

1. Close Ulanzi Studio.
2. In the configurator, open **Firmware… → Install deckd to flash**.
3. Unplug and replug the deck when asked.

The image goes through Ulanzi's own updater into the app partition only. The bootloader, kernel and the factory image used for reset-key recovery stay untouched. To go back to Ulanzi's firmware, hold the reset key while powering on the deck.

In a clone of this repository, the configurator flashes the image built there instead (see [Building from source](#building-from-source)).

To check what's installed, run `d200x-tool info`. It reports `"firmware":"deckd"` once deckd is running.

### ESP32 bridge (optional)

The bridge is a Seeed XIAO ESP32S3 wired to the deck's console UART inside the case. With it, the Home Assistant, MQTT, HTTP/UDP/Wake-on-LAN, OBS and Spotify keys work without the PC agent running. Keys that need the PC itself (programs, media, Discord, AgentDeck) still go through the agent. Everything works without the bridge, so skip this if you don't want to open the deck.

**You need:**
- a Seeed XIAO ESP32S3 (8 MB flash) with its U.FL antenna
- 30 AWG wire, an SS14 or 1N5817 Schottky diode, Kapton tape
- a soldering iron and a multimeter
- the deckd firmware on the deck (see [Firmware on the deck](#firmware-on-the-deck))
- a clone of this repository and [ESP-IDF v6.0.1](https://docs.espressif.com/projects/esp-idf/en/v6.0.1/esp32s3/get-started/windows-setup.html), installed to `C:\esp\v6.0.1\esp-idf`. The configurator looks there, or at `%IDF_PATH%`. The installer doesn't include the bridge firmware, so you build it yourself.

**Steps:**

1. **Flash the XIAO before wiring it.** Plug it into the PC by USB-C. In the configurator, open **ESP32 bridge…** and press **Build**, then **Flash over USB**. If the XIAO isn't found, hold BOOT, tap RESET, release BOOT and try again.
   Without the configurator, in PowerShell from `esp32-bridge\`:
   ```
   . C:\esp\v6.0.1\esp-idf\export.ps1
   idf.py build
   idf.py -p COM<n> flash monitor
   ```
2. **Wire it into the deck.** Use four wires:

   | Deck | XIAO |
   |---|---|
   | console TX (the pin next to `TP3`) | D0 |
   | console RX (the far pin) | D1 |
   | GND | GND |
   | 5 V of `CN2`, through the diode (band toward the XIAO) | 5V |

   - Leave the XIAO's 3V3, D6 and D7 unconnected.
   - Before powering up, check with the multimeter that 5 V and GND aren't shorted.
   - Plug in the antenna and stick it to a plastic wall of the case.
   - Put Kapton tape under the XIAO.

   [esp32-bridge/docs/WIRING.md](esp32-bridge/docs/WIRING.md) has the pin diagram and a staged bring-up that tests the receive line before the XIAO can drive the deck. Follow it for your first build.
3. **Turn the link on.** Reassemble the deck and plug it in. In **ESP32 bridge…**:
   - Tick **Bridge installed**. The deck saves it at once.
   - Tick the plugins that should run on the bridge. Set them up in Agent settings first, because the bridge takes their settings from there.
   - Enter your Wi-Fi name and password.
   - Press **Send settings to the bridge**.
4. **Check it.** Press **Check** in the same window. The status should show Wi-Fi connected and the plugins ready. The deck's status line shows `esp`, or `pc+esp` while the PC agent runs.

**Updating the bridge:** after the first USB flash you don't need to open the deck again. Press **Build**, then **Update over Wi-Fi**. The deck passes the image to the bridge. If the new image fails, the bridge rolls back to the old one, and it keeps its settings either way. From the command line: `d200x-tool bridge-ota esp32-bridge\build\esp32-bridge.bin`. Allow `d200x-tool` through the Windows Firewall when Windows asks.

**Turning it off:** untick **Bridge installed**. The deck closes the link, and all plugins run on the PC agent again.

**More:**
- [esp32-bridge/docs/WIRING.md](esp32-bridge/docs/WIRING.md): bridge config reference, routing between the bridge and the PC agent, troubleshooting
- [esp32-bridge/docs/PLUGINS.md](esp32-bridge/docs/PLUGINS.md): adding integrations through the config alone

## Using the configurator

- **Pages** (left): add, delete and rename pages. Keys that open a page follow when you rename it.
- **Deck preview** (middle): click a key or knob to edit it. Ctrl+C, Ctrl+X and Ctrl+V copy keys between slots.
- **Inspector** (right): the key's action, label and icon, colours, *States & looks*, progress indicator and press effect.
- **Library** (bottom): ready-made keys for the keyboard, pages, apps, system, media, Home Assistant, OBS, Spotify, Discord and AgentDeck. **States** in the top bar lists every live state the agents report.
- **Save to deck** sends the configuration and any new icons to the deck. Your edits are also kept locally, so unsaved work survives a restart. The window reopens at its last size and position.

## Editing with an AI assistant

While the configurator runs, it serves the [Model Context Protocol](https://modelcontextprotocol.io) on `http://127.0.0.1:9131/mcp`. It accepts connections from this computer only. The status line shows **MCP :9131** while it's running.

To connect Claude Code:

```
claude mcp add --transport http d200x-configurator http://127.0.0.1:9131/mcp
```

A clone of this repository already registers it in [.mcp.json](.mcp.json).

The assistant edits the configuration that is open in the window:
- **Live:** you see each change as it happens.
- **Undo:** changes can be undone.
- **Safe with your own edits:** nothing it does is overwritten by your next save.
- **Deck only on save:** nothing reaches the deck until the assistant or you save.

Tools: `status`, `get_config`, `set_key`, `set_knobs`, `patch_config`, `rename_page`, `make_icon`, `show`, `undo`, `save_to_deck`, `load_from_deck`, `list_states`.

To use another port, set `D200X_MCP_PORT`. `D200X_CONFIG_DIR` points the configurator at a separate settings folder, for example for a second layout.

## Repository layout

| Path | Content |
|---|---|
| `d200x-configurator/` | desktop app (Rust, egui) |
| `d200x-agent/` | PC agent: plugins, state feed, autostart (`bridge/` holds the Node part for AgentDeck) |
| `d200x-tool/` | command-line tool for the vendor HID protocol and deckd |
| `d200x-core/` | shared host code: HID transport, monitors, autostart |
| `deck-config/` | the configuration model shared by deck, configurator and agent |
| `deck-icons/` | icon rendering (Material Design Icons, images, animations) |
| `d200x-device/deckd/` | the firmware app running on the deck |
| `d200x-device/zkshim/` | tiny loader that starts deckd from the vendor app framework |
| `d200x-device/image/` | builds the flashable `update.img` |
| `esp32-bridge/` | optional ESP32 Wi-Fi bridge (C, ESP-IDF) |
| `installer/` | Windows installer (WiX) |
| `docs/`, `research/`, `INVESTIGATION.md` | plugin design, USB protocol notes and the hardware investigation |

## Building from source

**Windows programs:** you need [Rust](https://rustup.rs) (stable, MSVC).

```
cd d200x-configurator && cargo build --release
cd d200x-agent        && cargo build --release
cd d200x-tool         && cargo build --release
```

`start-configurator.ps1` builds the configurator when its sources changed, then starts it.

**Deck firmware:** both parts are linked with `rust-lld`, so no cross toolchain is needed. Packing the image needs WSL (Ubuntu) with `squashfs-tools`, and installing it needs ADB from the Android platform tools.

```
rustup target add armv7-unknown-linux-musleabihf armv7-unknown-linux-gnueabihf
cd d200x-device\deckd  && cargo build --release
cd d200x-device\zkshim && cargo build --release
python -I d200x-device\image\mkimage.py
```

**Installer:** `installer\build.ps1` builds the programs, the firmware image, the MSI and the setup program into `dist\`. Besides the tools above, it needs [WiX 5](https://wixtoolset.org) (`dotnet tool install --global wix --version 5.0.2`) and Node.js.

**ESP32 bridge:** see [esp32-bridge/README.md](esp32-bridge/README.md).

## License

[MIT](LICENSE). The bundled Material Design Icons are Apache-2.0. The agent's Node packages are MIT and MPL-2.0.
