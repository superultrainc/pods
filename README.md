<h1 align="center">Pods</h1>

<p align="center"><b>AirPods battery, listening controls and the high-resolution microphone, on the Linux desktop.</b></p>

<p align="center">
  <a href="#supported-desktops">Supported desktops</a> &nbsp;·&nbsp;
  <a href="#install">Install</a> &nbsp;·&nbsp;
  <a href="#cli-and-d-bus">CLI and D-Bus</a> &nbsp;·&nbsp;
  <a href="#superwhisper-linux-integration">Superwhisper</a>
</p>

<table>
<tr>
<td width="33%" valign="top" align="center"><img src="docs/panel-model-pro3.png" alt="The Omarchy panel for AirPods Pro 3: battery for each pod and the case, listening mode with the Adaptive noise slider, Conversation Awareness, One-Bud ANC and ear detection" width="100%"><br>AirPods Pro 3</td>
<td width="33%" valign="top" align="center"><img src="docs/panel-model-airpods4.png" alt="The Omarchy panel for AirPods 4 with Off, Transparency, Adaptive and Noise Cancellation" width="100%"><br>AirPods 4</td>
<td width="33%" valign="top" align="center"><img src="docs/panel-model-max2.png" alt="The Omarchy panel for AirPods Max 2 with one headphones battery row" width="100%"><br>AirPods Max 2</td>
</tr>
</table>

Pods brings AirPods battery readings, listening controls, ear detection and
high-resolution microphone capture to Linux. It captures microphone audio
alongside A2DP playback and leaves the playback profile under PipeWire and
WirePlumber control.

Pods comes from Superwhisper. One daemon, `podsd.service`, talks to the
AirPods and serves every desktop below, the `pods` command line and a session
D-Bus API. It also gives [Superwhisper Linux](#superwhisper-linux-integration)
the AirPods microphone as a PipeWire source for dictation.

## Supported desktops

| Desktop | Surface | What it shows | How to enable it |
|---|---|---|---|
| Omarchy | `superwhisper.pods` bar widget | Battery for each pod and the case, listening mode, Adaptive noise level, Conversation Awareness, One-Bud ANC and ear detection | The installer links and enables it. |
| GNOME Shell 46 to 51 | `pods@superwhisper.com` extension | The same levels and controls in a top bar menu, plus an AirPods tile in Quick Settings | The installer links it and tries to enable it. Log out and back in once so GNOME Shell finds it. |
| KDE Plasma 6 | `com.superwhisper.pods` widget | The lowest bud's battery in the panel; levels and controls in its popup | The installer links it. Add Pods from Add Widgets, or show it in the System Tray settings. |
| Waybar on Hyprland or Sway | Tray icon, or a `custom/pods` module | Tray icon: battery tooltip and the controls menu. Module: the lowest battery as text | The tray icon needs nothing. For the module, follow the [Waybar recipe](docs/waybar.md). |
| Other StatusNotifierItem trays | Tray icon | Device and battery in the tooltip; levels and controls in the menu | Built into the daemon. It shows on any panel that runs a StatusNotifierItem watcher, unless a surface above replaces it (see [Tray icon](#tray-icon)). |

### Omarchy

The installer registers the `superwhisper.pods` widget on Omarchy. The panel
displays battery levels for each pod and the case and exposes the listening
modes the connected model supports, Conversation Awareness, One-Bud ANC and
ear detection.

<details>
<summary><b>Keys and settings</b></summary>

Press `j`/`k` or the arrow keys to move, Enter or Space to activate, and Esc to
close. Enter on Ear detection opens its choices, and `e` steps through them.

The bar mark turns the theme's urgent colour when a pod or the headphones drop
to 20 percent and are not charging, and its tooltip names the device, the
levels and the mode. The widget hides when the AirPods disconnect. To keep it
visible, or to show the lowest battery percentage beside the mark:

```sh
omarchy bar set superwhisper.pods hideWhenDisconnected false --json
omarchy bar set superwhisper.pods showBatteryPercent true --json
```

</details>

### GNOME Shell

The installer links the `pods@superwhisper.com` extension on GNOME Shell 46
through 51. It shows battery levels and listening controls in the top bar, and
adds an AirPods tile to Quick Settings: pressing it turns noise control off and
back to the last mode, and its menu holds the same controls as the top bar.
Log out and back in once so GNOME Shell discovers the extension. If needed,
open GNOME Extensions or run `gnome-extensions enable pods@superwhisper.com`.
With Home Manager, see [NixOS and Home Manager](docs/nix.md#desktop-surfaces).

### KDE Plasma 6

On Plasma 6 the installer links the `com.superwhisper.pods` widget. Add Pods
to a panel from Add Widgets, or show it in the System Tray settings. It shows
the lowest bud's battery in the panel and opens battery levels, listening
modes, Conversation Awareness, One-Bud ANC and ear detection on click. Middle
click cycles the listening mode, and the scroll wheel steps Adaptive noise by
5% while Adaptive is on. Restart `podsd.service` after placing the widget so
the daemon drops its own tray item in favour of it. With Home Manager, see
[NixOS and Home Manager](docs/nix.md#desktop-surfaces).

### Tray icon

Pods provides a built-in D-Bus tray item and menu. It appears on KDE Plasma
and in the Waybar tray on Hyprland and Sway when AirPods are connected or
reporting battery levels nearby. Middle click cycles the listening mode, and
scrolling steps the Adaptive level by 5 percent while Adaptive is on.

The daemon normally suppresses the tray item when it finds the Omarchy widget,
when GNOME Shell reports the GNOME extension enabled, or when the Plasma widget
is placed on a panel or in the system tray. If GNOME Shell does not answer when
the daemon starts, an installed extension still suppresses it. Set
`PODS_TRAY=0` or `PODS_TRAY=1` in the daemon's environment to disable or force
the tray.

To show the battery as text in Waybar instead of the icon, see
[Waybar](docs/waybar.md).

## Install

Run this from a terminal as your regular user.

```sh
curl -fsSL https://github.com/superultrainc/pods/releases/latest/download/install.sh | sh
```

The installer selects the x86-64 or ARM64 bundle, verifies its SHA-256 checksum,
installs the PipeWire and BlueZ dependencies, and starts the `podsd.service`
systemd user unit. Pass `sh -s -- --version 1.0.0` to select a release, or
`sh -s -- --version 1.0.0 --dry-run` to see its download URLs.

The same installer serves the Arch, Debian, Fedora and openSUSE families. It
finds the system package manager and installs the three packages Pods needs
with it. On NixOS, use the flake instead.

| Family | Distributions | Package manager | Packages |
|---|---|---|---|
| Arch | Omarchy, Arch, CachyOS | `pacman`, or `omarchy pkg add` on Omarchy | `pipewire pipewire-pulse bluez` |
| Debian | Ubuntu 24.04 or later, Linux Mint 22 or later, Debian 13 (trixie) or later | `apt-get` | `pipewire pipewire-pulse bluez` |
| Fedora | Fedora 40 or later, RHEL, AlmaLinux, Rocky Linux and CentOS Stream 10 | `dnf` | `pipewire pipewire-pulseaudio bluez` |
| openSUSE | openSUSE Tumbleweed | `zypper` | `pipewire pipewire-pulseaudio bluez` |
| NixOS | NixOS, or Nix with Home Manager | The Pods flake | See [NixOS and Home Manager](docs/nix.md) |

<details>
<summary><b>Manual or source installation</b></summary>

Download the archive for your architecture and its matching `.sha256` from
[GitHub Releases](https://github.com/superultrainc/pods/releases), then run the
bundled installer from your terminal. For x86-64 and version 1.0.0:

```sh
sha256sum --check pods-linux-x86_64-1.0.0.tar.zst.sha256 &&
  tar --zstd -xf pods-linux-x86_64-1.0.0.tar.zst &&
  cd pods-linux-x86_64-1.0.0 &&
  ./install.sh
```

From a checkout, run `./setup --from-source` to build with the pinned Rust
toolchain, or `./setup --binary /path/to/pods` to use a matching build.

</details>

<details>
<summary><b>Uninstall</b></summary>

Run `./uninstall.sh` from a bundle or `./setup --uninstall` from the checkout.
Pairing keys and state are kept by default. Add `--purge` to delete the state
directory when it resolves inside your home.

</details>

## Requirements

- x86-64 or ARM64 Linux with a systemd user session, BlueZ, and PipeWire with
  PulseAudio compatibility. The installer adds the packages listed above,
  except on NixOS, where the system configuration provides them.
- The web installer itself needs `curl`, `tar`, `zstd`, `coreutils`, `bash`,
  `diffutils`, `findutils` and `util-linux`, and prints the command to install
  any that are missing.

### BlueZ experimental features

Set `Experimental = true` under `[General]` in `/etc/bluetooth/main.conf` to let
BlueZ expose the advertisement monitor. This allows Pods to see case battery,
lid and ear state while the AirPods are away. Restart the Bluetooth service or
reboot to apply the setting. The installer prints a reminder when this is off.

## CLI and D-Bus

```sh
pods status
pods watch
pods set noise anc
pods-ctl status
busctl --user introspect com.superwhisper.Pods /com/superwhisper/Pods com.superwhisper.Pods1
```

The session bus name is `com.superwhisper.Pods`, the object path is
`/com/superwhisper/Pods`, and the interface is `com.superwhisper.Pods1`.
Errors start with `com.superwhisper.Pods1.Error.`. See the [D-Bus API](docs/dbus-api.md)
and the [local socket protocol](docs/protocol-1.md) for integration details.

## Superwhisper Linux integration

Pods exposes the high-resolution AirPods input as a PipeWire source on demand.
Superwhisper Linux identifies Pods devices by the `pods_input.` node prefix and
the `pods.device.id` card property. See the [D-Bus API](docs/dbus-api.md) for
dictation methods and source discovery.

## Credits and license

Pods credits Kavish Devar and [LibrePods](https://github.com/librepods-org/librepods)
for the AirPods protocol work. Pods source is released under the [MIT License](LICENSE).

The three product outlines in `AirPodsIcon.qml`,
`packaging/icons/pods-{buds,pro,max}-symbolic.svg`, and their rasterized tray
bitmaps in `crates/daemon/src/daemon/tray/{buds,pro,max}.argb` come from
[Apple's AirPods page](https://www.apple.com/airpods/). Apple, AirPods and
AirPods Max are Apple Inc. trademarks. Apple does not sponsor or endorse Pods.
The MIT license excludes Apple's outlines.
