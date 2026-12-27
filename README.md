# OpenDeck OS

An open-source controller for Stream Deck–style devices (Elgato, Mirabox/Ajazz, Ulanzi and others).
A native desktop app for macOS and Windows (GPUI) drives the hardware, and an iPhone/iPad app works as a remote deck.

## Layout
| Path | What it is |
|---|---|
| `core/` | Rust core: device drivers, profiles, actions, Stream Deck plugin host, WebSocket bridge, and the `opendeckd` headless host |
| `app/` | GPUI desktop app (macOS/Windows/Linux): profile editor, device loop, and built-in remote server |
| `ui/` | Web remote deck (`index.html`) and web profile editor (`editor.html`) |
| `ios/` | Xcode project (XcodeGen): the SwiftUI iPhone/iPad remote deck, and the macOS app target that wraps the Rust build |

## How it runs on each platform
- **macOS / Windows**: the GPUI app talks to decks directly over USB HID.
- **iOS / iPadOS**: GPUI has no iOS target, and iOS apps cannot reach third-party USB HID devices. The SwiftUI app in `ios/`
  therefore connects to a desktop host over WebSocket as a **remote deck** (host address + pairing token).
  Opening `http://<computer>:7878` in Safari gives the same deck without the app.

## Supported devices
| Device | Status |
|---|---|
| Elgato Stream Deck Original / V2 / MK.2 / Mini / XL | Implemented; **not tested on hardware** (packet encoding is unit-tested) |
| Elgato Stream Deck + / + XL | Implemented (keys, dials, LCD strip: tap = dial press, swipe = page); not tested on hardware |
| Elgato Stream Deck Neo / Studio / Pedal | Implemented; not tested on hardware (Neo empty touch points page back/forth; Studio dial rings unsupported) |
| Mirabox HSV293S (`5548:6670`) | **Verified on hardware** (see below). Reports key presses only |
| Ajazz AKP153/E/R (+rev2), AKP815 | Experimental (same family as the HSV293S, based on community drivers) |
| Ajazz AKP03/E/R (+rev2), Mirabox N3/N3EN | Experimental: 6 display keys + 3 buttons + 3 dials |
| Ajazz AKP05/E/E Pro/CN Pro, Mirabox N4/N4E/N4 Pro, VSDInside N4, Soomfon CN003, Redragon SS552, Mars Gaming MSD-Pro, Streonor S10 Pro | Experimental: 10 display keys (5×2) + 4 dials. Dial screens and the touch bar are not drawn yet (touch areas act as dial presses) |
| Ulanzi D200 (`2207:0019`) | Experimental: 13 keys (5×3; the bottom-right two cells are the clock window). Pages are uploaded as one ZIP |
| Ulanzi AU05 Vibe Key (`fff1:00dd`) | **Verified on hardware** (macOS): 3 keys + knob (turn left, press, turn right). Battery level and charging show next to "Connected". Do not run Ulanzi Studio at the same time (both would get the keys). When OpenDeck OS quits, the keypad goes back to its own shortcuts within a second |

The AU05 encrypts its reports. OpenDeck OS finds the key in an installed Ulanzi Studio and checks it when the device connects;
it can also be given with `OPENDECK_AU05_KEY`.

### Bringing up a new Mirabox/Ajazz model
```sh
cargo run --bin opendeckd -- --list-hid                  # 1) find the VID:PID (and which driver claims it)
cargo run --bin opendeckd -- --probe 5548:6670           # 2) press keys and watch the raw reports
cargo run --bin opendeckd -- --test-pattern 5548:6670    # 3) paint each key with its number: 1..N, left→right, top→bottom, upright
```
Dials are mapped to extra keys after the grid: plain buttons first, then three per dial `[turn left, press, turn right]`.
If a device is listed with driver `-`, add its ID, key order and image size to `MODELS` in `core/src/device/mirabox.rs`.
Linux needs the udev rule in `packaging/linux/99-opendeckos.rules`; macOS may ask for Input Monitoring.

### Mirabox HSV293S (5548:6670) test results
| Item | Result |
|---|---|
| 15 keys (5×3) show images | Yes (Orange Pi 4 Pro, libusb) |
| Image format | 85×85 JPEG, rotated 270° |
| Key numbering | Hardware slots run right→left, top→bottom |
| Input | Reports start with `ACK`; byte 9 is the 1-based slot. No key-up events |
| Side strip (slots 15–17) | Images shown; enabled with `strip: 3` as keys 15–17 |
| End to end (detect → press → action → page switch → redraw) | Yes, all 15 positions, including Korean labels |

Some USB ports behind hubs on the Orange Pi 4 Pro make the device re-enumerate on a key press; other ports work.
If the Linux kernel lacks `CONFIG_HIDRAW`, hidapi's default backend cannot see devices, so Linux builds use libusb.
The protocol was implemented from the public sources of [opendeck-akp153](https://github.com/4ndv/opendeck-akp153) and `mirajazz` (MPL-2.0).

## Profiles, pages and app switching
- Each connected device has its own **profiles**, and each profile has its own **pages** of keys.
  They are stored in `~/.opendeckos/devices/<model>.json`. A new device starts with one profile: a copy of the default profile
  if the grid matches, otherwise an empty one shaped like the device. Two devices of the same model share their profiles.
- `~/.opendeckos/profile.json` is the single profile of the remote deck (iPhone/iPad/browser).
- **Automatic switching**: give a profile a list of apps, and the deck switches to that profile while one of them is in front,
  then back to the profile you had picked. A page can also list apps, which switches pages inside the current profile.
  - macOS: app name or bundle id (`Safari`, `com.microsoft.VSCode`), read with `lsappinfo` (no permission needed)
  - Windows: executable name (`code.exe` or `code`)
  - Linux: process name via `xdotool` on X11 (Wayland is not supported)
- The **Switch Profile** action changes profile from a key.

## Actions
| Action | Notes |
|---|---|
| Website | `http`, `https` and `mailto` only. The key shows the site's `apple-touch-icon.png` or `favicon.ico`, cached in `~/.opendeckos/icon-cache/` |
| Open App | App name (`Safari`) or path. The key shows the app's icon (macOS; not yet on Windows) |
| Hotkey | `cmd+shift+4`, `ctrl+c`, `f1`–`f20`, arrows, etc. Use **Record** in the editor to press the shortcut instead of typing it. On macOS, letters are sent by key position so shortcuts work with any input source; sending keys needs the **Accessibility** permission (the log says so if it is missing). Try it with `opendeckd --send-hotkey "cmd+n"` |
| Media | Play/Pause, Next Track, Previous Track (hotkey names `playpause`, `nexttrack`, `prevtrack`). Linux: needs `playerctl` |
| Sound & Screen | The computer's volume (Volume Up, Volume Down, Mute) and screen brightness (Screen Brighter, Screen Dimmer). Hotkey names: `volumeup`, `volumedown`, `mute`, `brightnessup`, `brightnessdown`. Linux: volume through `wpctl`, `pactl` or `amixer`; brightness through `brightnessctl` (laptop panel) or `ddcutil` (external monitor), which must be installed. Windows: laptop panels, and external monitors with DDC/CI. macOS: sent as the keyboard's brightness keys, so only displays those keys control |
| Run Command | A shell command on the host |
| Go to Page / Next Page / Previous Page | Page navigation |
| Page Indicator | Shows `current / total` and the page name; pressing it goes to the next page |
| Switch Profile | Shows another profile of the same device, by name |
| Deck Brighter / Deck Dimmer | Changes the deck's screen brightness by 10% (10–100%) and saves it in the profile. On the remote deck it changes every connected device. No effect on the AU05 |
| Dial + LCD | One action for a whole dial, see below. Listed only for devices with dials |
| Clock / Date | Display only. The clock updates every minute |
| Stream Deck plugin actions | See below |

### Dial + LCD actions
One action covers turning, pressing and, on the Stream Deck + and + XL, the dial's part of the LCD strip (icon, title, value and
level bar; tapping it is a press). Drop it on a dial or its LCD; it replaces the dial's three separate keys while it is there.

| Action | Turn | Press | LCD shows |
|---|---|---|---|
| Volume | Computer volume | Mute | Volume or "Muted" |
| Screen | Computer screen brightness by 10% | Full brightness | Brightness (Linux; Windows: external monitors only; not on macOS) |
| Deck | Deck brightness by 5% | Dim (10%) or full | Brightness |
| Media | Previous / next track | Play / pause | Cover, track title and artist; dimmed cover while paused |
| Pages | Previous / next page | First page | Page name and number |
| Shortcuts | A shortcut each way | A third shortcut | Title only |

They need the same tools and permissions as the matching key actions. Volume changes made elsewhere show up within about 2 seconds.

What the Media dial shows comes from `playerctl` on Linux (any MPRIS player, browsers included), from the system's media controls on
Windows (any app that uses them), and on macOS from Spotify and Music only; macOS asks once per app to allow it. A cover the player
gives as a web address (Spotify) is downloaded from there. A title set on the dial replaces the artist, an icon replaces the cover.

Keys without their own picture are drawn like the Stream Deck app: a coloured tile per kind of action with a white icon and the title
underneath. If you pick a background colour, the icon is drawn on that colour instead.

Profile files use these action types: `open_url`, `open_app`, `hotkey`, `run`, `page`, `next_page`, `prev_page`,
`page_indicator`, `switch_profile`, `brightness` (`delta` in percent), `clock`, `date`, `plugin`, and `dial` on a dial's press key (`control`: `volume`,
`screen_brightness`, `deck_brightness`, `media`, `pages` or `keys`; `keys`: `[left, press, right]` shortcuts for `keys`).

## Editor (desktop app)
`cargo run -p opendeckos` opens it. The layout follows the Stream Deck app.
- **Settings** (home screen): update check, phone pairing details, Discord status. Hovering a deck on the home screen enlarges it.
- **Top left**: one tab per device (plus *Remote deck* while a phone or browser is connected). The first connected device opens by default.
- **Profile bar**: pick, add, rename or delete profiles, and list the apps that switch to the profile.
- **Centre**: the device as it looks, each key drawn exactly as the hardware shows it. Drag keys to move them.
  Devices with dials show knobs (↺ turn left · ● press · ↻ turn right): beside the keys on the AU05, in a row below on the AKP05/N4.
- **Right**: actions (System, Media, Sound & Screen, Discord, Navigation, Display, Dial + LCD on devices with dials, and one group per installed plugin), searchable.
  Drag an action onto a key, or select a key and click an action.
- **Bottom**: the selected key: title, background colour, image, and the action's settings. Plugin actions open their
  Property Inspector in the browser.
- Under the canvas: page dots, `+ Page`, rename, reorder and delete pages, the number of side keys, and the apps that show the page.
- The search box at the top searches labels, actions and page names on every page.
- Changes **save automatically**. Validation errors are shown at the top and nothing is saved until they are fixed.
  Deleting or moving pages keeps "Go to Page" keys pointing at the same pages.

The web editor (`http://127.0.0.1:7878/editor?token=…`) edits the remote deck's profile.

## Stream Deck plugins
OpenDeck OS runs Stream Deck SDK plugins (`*.sdPlugin`). Install with **Install plugin…** in the app or
`opendeckd --install-plugin file.streamDeckPlugin` (a folder also works); they go to `~/.opendeckos/plugins/`.
- **Marketplace** (home screen and action panel) searches the plugins on the Elgato Marketplace. Downloading needs an Elgato account, so
  **Get** opens the plugin's page in your browser: sign in, get it, and choose *Download* in the menu next to *Open in Stream Deck*. The app
  watches your download folder meanwhile and offers to install the file.
- Copy-protected (DRM) Marketplace plugins run only in Elgato's own app and are refused. Elgato has required DRM support of new plugins since
  January 2026 and of updates since February 2026; those are marked "Likely protected". The Marketplace lists no Linux plugins.
- Node.js plugins run with the system `node` (set `OPENDECK_NODE` to choose one); native plugins run directly.
  **Node.js must be installed.** Old HTML plugins (`CodePath: *.html`) are not supported (marked in the list).
- Events: `willAppear/willDisappear`, `keyDown/keyUp`, `didReceiveSettings`, `didReceiveGlobalSettings`, `deviceDidConnect`,
  `propertyInspectorDidAppear/Disappear`, `sendToPlugin`. Commands: `setSettings/getSettings`, `setGlobalSettings/getGlobalSettings`,
  `setTitle`, `setImage` (PNG/JPEG/SVG data URLs), `setState`, `showOk/showAlert`, `openUrl`, `logMessage`, `sendToPropertyInspector`.
- Reports itself as Stream Deck 7.1 (SDK v3). Not yet supported: dial/touch (`Encoder`) actions, multi-actions, plugin-driven profile switching, resources.
- Logs: `<plugin>/logs/` and `~/.opendeckos/logs/<uuid>.log`. Global settings: `~/.opendeckos/plugin-settings/`.
- Tested with a plugin built on Elgato's `@elgato/streamdeck` 3.0.7: install, key presses, saving settings, page switches and the Property Inspector.
- Plugins are programs running as your user. Only install plugins you trust. The SDK socket and Property Inspectors are loopback-only.

## Build and run
```sh
cargo test -p opendeck-core              # core tests
cargo run -p opendeckos                  # desktop app (OPENDECK_LAN=1 lets iPhone/iPad connect)
cargo run --bin opendeckd                # headless host on 127.0.0.1:7878
cargo run --bin opendeckd -- --lan       # headless host reachable from the LAN (token required)
scripts/bundle-macos.sh                  # "OpenDeck OS.app" with its icon in target/release (macOS)
cd ios && xcodegen && open OpenDeckOS.xcodeproj   # iOS app and macOS app target in Xcode
```
The pairing token is in `~/.opendeckos/token`.

On machines with little memory (about 12 GB), building the GPUI app can run out of RAM; use
`scripts/lowmem-cargo.sh build -p opendeckos` (two jobs, and the build is the first OOM victim).

## Releases (CI)
Publishing a GitHub release builds the apps:
- **Windows and macOS**: GitHub Actions (`.github/workflows/release.yml`) attaches two files to the release:
  `OpenDeckOS-windows-x64.zip` (`OpenDeck OS.exe` and `opendeckd.exe`) and `OpenDeckOS-macos.dmg`
  (universal `OpenDeck OS.app`). It can also be started by hand from the Actions tab.
  The Mac app is signed with Developer ID and notarized when these repository secrets exist:
  `MACOS_CERT_P12` (base64 of a "Developer ID Application" `.p12`) and `MACOS_CERT_PASSWORD`, plus the
  App Store Connect API key `ASC_KEY_ID`, `ASC_ISSUER_ID`, `ASC_KEY_P8` for notarization. Without the certificate
  it is signed ad hoc (on first launch, right-click the app and choose Open). Only the team's Account Holder can
  create a Developer ID certificate.
- **iOS**: Xcode Cloud (team `77ZHH246D9`, workflow `Default`) archives the `OpenDeckOS` scheme for App Store Connect
  when a tag is pushed (a GitHub release creates one). Xcode Cloud workflows live in App Store Connect, not in the
  repository: edit them in Xcode under *Product → Xcode Cloud → Manage Workflows*. The `OpenDeckOS-macOS` scheme
  (built by `scripts/xcode-build-rust.sh`, Rust installed by `ios/ci_scripts/ci_post_clone.sh`) can be archived
  the same way for a Developer ID build; the DMG on GitHub comes from GitHub Actions instead.

After editing `ios/project.yml`, run `xcodegen` in `ios/` and commit the regenerated project (Xcode Cloud needs it in the repository).

## Security
- The remote server listens on loopback only unless `--lan` / `OPENDECK_LAN=1`; WebSocket connections need the token.
- Remote clients only send key numbers; what runs is decided by the host's profile.
- Editing profiles (which can define shell commands) is allowed from the local machine only.
- The WebSocket is plain `ws://`: use it on a trusted LAN only.

## Limitations
- The iOS app has not been run on a device yet.
- The Windows build comes from CI; the app has not been tried on a Windows machine.
- Windows: no app icons on Open App keys.
- Dial screens and touch bars (AKP05/N4) are not drawn.
- See [docs/ROADMAP.md](docs/ROADMAP.md).
