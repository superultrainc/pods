# Pods

Pods brings AirPods battery readings, listening controls, ear detection and
high-resolution microphone capture to Linux. It captures microphone audio
alongside A2DP playback and leaves the playback profile under PipeWire and
WirePlumber control.

## Install on Linux

Run this from a terminal as your regular user.

```sh
curl -fsSL https://github.com/superultrainc/pods/releases/latest/download/install.sh | sh
```

The installer selects the x86-64 or ARM64 bundle, verifies its SHA-256 checksum,
installs the PipeWire and BlueZ dependencies, and starts the `podsd.service`
systemd user unit. Pass `sh -s -- --version 1.0.0` to select a release, or
`sh -s -- --version 1.0.0 --dry-run` to see its download URLs.

Supported distributions are Omarchy, Arch, CachyOS, Ubuntu 24.04 or later,
Linux Mint 22 or later, Debian 13 (trixie) or later, Fedora 40 or later,
RHEL, AlmaLinux, Rocky Linux and CentOS Stream 10, and openSUSE Tumbleweed.
On NixOS, use the flake below.

### Manual or source installation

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

Run `./uninstall.sh` from a bundle or `./setup --uninstall` from the checkout.
Pairing keys and state are kept by default. Add `--purge` to delete the state
directory when it resolves inside your home.

### NixOS and Home Manager

Both `x86_64-linux` and `aarch64-linux` are supported. Try the package with
`nix run github:superultrainc/pods -- --version`. The flake also provides an
overlay with `pkgs.pods`.

Add the flake input and import its Home Manager module into your user
configuration.

```nix
# flake.nix inputs
inputs.pods.url = "github:superultrainc/pods";

# Home Manager configuration with inputs passed as a special argument
imports = [ inputs.pods.homeManagerModules.default ];
services.pods.enable = true;
```

The module installs both CLI names and the hardened user service. Enable BlueZ
and PipeWire with PulseAudio compatibility in the system configuration.

## Desktop controls

### Omarchy

The installer registers the `superwhisper.pods` widget on Omarchy. The panel
displays battery levels for each pod and the case and exposes the listening
modes the connected model supports, Conversation Awareness, One-Bud ANC and
ear detection. Press `j`/`k` or the arrow keys to move, Enter or Space to activate,
and Esc to close. Enter on Ear detection opens its choices, and `e` steps through
them. The bar mark turns the theme's urgent colour when a pod or the headphones
drop to 20 percent and are not charging, and its tooltip names the device, the
levels and the mode. The widget hides when the AirPods disconnect. To keep it
visible, or to show the lowest battery percentage beside the mark:

```sh
omarchy bar set superwhisper.pods hideWhenDisconnected false --json
omarchy bar set superwhisper.pods showBatteryPercent true --json
```

![The AirPods panel in the Omarchy bar](preview.png)

### KDE Plasma

On Plasma 6 the installer links the `com.superwhisper.pods` widget. Add Pods
to a panel from Add Widgets, or show it in the System Tray settings. It shows
the lowest bud's battery in the panel and opens battery levels, listening
modes, Conversation Awareness, One-Bud ANC and ear detection on click. Middle
click cycles the listening mode, and the scroll wheel steps Adaptive noise by
5% while Adaptive is on. Restart `podsd.service` after placing the widget so
the daemon drops its own tray item in favour of it.

For Home Manager, set `services.pods.plasmaWidget.enable = true;` alongside
`services.pods.enable`.

### Waybar and other trays

Pods provides a built-in D-Bus tray item and menu. It appears on KDE Plasma
and in the Waybar tray on Hyprland and Sway when AirPods are connected or
reporting battery levels nearby. Middle click cycles the listening mode, and
scrolling steps the Adaptive level by 5 percent while Adaptive is on. Set
`PODS_TRAY=0` or `PODS_TRAY=1` in the daemon's environment to disable or force
the tray. The daemon normally suppresses it when it finds the Omarchy widget,
when GNOME Shell reports the GNOME extension enabled, or when the Plasma widget
is placed on a panel or in the system tray. If GNOME Shell does not answer when
the daemon starts, an installed extension still suppresses it.

To show the battery as text in Waybar instead, add a `custom/pods` module fed
by `pods watch`, which prints the state as one JSON line per change. Save this
filter as `~/.config/waybar/pods.jq`; it needs `jq`:

```jq
# Reads the state lines `pods watch` prints and writes one Waybar line for each.
def mode: .noise_mode as $m
  | if $m >= 0 and $m <= 3 then ["Off", "Noise Cancellation", "Transparency", "Adaptive"][$m] else empty end;
(if .is_headset then [["", .headset]] else [["L ", .left], ["R ", .right]] end
  | map(select(.[1].available == true))) as $cells
| if ($cells | length) == 0 then {text: ""} else
    ($cells | map(.[1].level) | min) as $low
    | {
        text: "\($low)%",
        percentage: $low,
        tooltip: ([([.model_name, .device_name] | map(select(. != null and . != "")) | first) // "AirPods",
                   ($cells | map("\(.[0])\(.[1].level)%") | join(" ")),
                   (if .connected then (if .supports_noise_control then mode else empty end) else "Not connected" end)]
                  | join(" · ")),
        class: ((if .connected then ["connected"] else ["away"] end)
                + (if any($cells[]; .[1].level <= 20 and .[1].charging != true) then ["low"] else [] end))
      }
  end
```

Then add the module to the Waybar configuration and style its classes. An
empty `text` hides the module, so it disappears when nothing is heard and,
through the final `echo`, while the daemon is stopped:

```json
"custom/pods": {
  "exec": "pods watch | jq --unbuffered --compact-output --from-file ~/.config/waybar/pods.jq; echo '{\"text\": \"\"}'",
  "return-type": "json",
  "restart-interval": 5,
  "format": "{text}"
}
```

```css
#custom-pods.away { opacity: 0.6; }
#custom-pods.low { color: #e05a5a; }
```

### GNOME Shell

The installer links the `pods@superwhisper.com` extension on GNOME Shell 46
through 51. It shows battery levels and listening controls in the top bar, and
adds an AirPods tile to Quick Settings: pressing it turns noise control off and
back to the last mode, and its menu holds the same controls as the top bar.
Log out and back in once so GNOME Shell discovers the extension. If needed,
open GNOME Extensions or run `gnome-extensions enable pods@superwhisper.com`.

For Home Manager, set `services.pods.gnomeExtension.enable = true;` alongside
`services.pods.enable`, then enable the extension in GNOME after logging in.

## Superwhisper Linux integration

Pods exposes the high-resolution AirPods input as a PipeWire source on demand.
Superwhisper Linux identifies Pods devices by the `pods_input.` node prefix and
the `pods.device.id` card property. See the [D-Bus API](docs/dbus-api.md) for
dictation methods and source discovery.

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

## BlueZ experimental features

Set `Experimental = true` under `[General]` in `/etc/bluetooth/main.conf` to let
BlueZ expose the advertisement monitor. This allows Pods to see case battery,
lid and ear state while the AirPods are away. Restart the Bluetooth service or
reboot to apply the setting.

## Credits and license

Pods credits Kavish Devar and [LibrePods](https://github.com/librepods-org/librepods)
for the AirPods protocol work. Pods source is released under the [MIT License](LICENSE).

The three product outlines in `AirPodsIcon.qml`,
`packaging/icons/pods-{buds,pro,max}-symbolic.svg`, and their rasterized tray
bitmaps in `crates/daemon/src/daemon/tray/{buds,pro,max}.argb` come from
[Apple's AirPods page](https://www.apple.com/airpods/). Apple, AirPods and
AirPods Max are Apple Inc. trademarks. Apple does not sponsor or endorse Pods.
The MIT license excludes Apple's outlines.
