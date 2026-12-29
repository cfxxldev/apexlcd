# apexlcd

Shows the time and date on the OLED of the SteelSeries Apex Pro, on Linux and without any SteelSeries software.

- Time (`20:48`) with the weekday and date below (`Sun 27.12.2026`)
- Burn-in protection: the image shifts slightly every minute
- The display stays dark while the screen is locked
- Runs as a systemd user service, without root privileges

## Supported hardware

Only the Apex Pro with USB ID `1038:1610` and a 128×40 pixel OLED. To check whether your keyboard matches:

```sh
lsusb -d 1038:1610
```

## Installation

### Arch Linux

The PKGBUILD builds the matching version tag from GitHub, not the local working tree:

```sh
git clone https://github.com/cfxxldev/apexlcd.git
cd apexlcd/packaging
makepkg -si
```

### Other distributions

You need Rust 1.85 or later, `pkg-config`, and the development files for libdbus and libudev.

```sh
git clone https://github.com/cfxxldev/apexlcd.git
cd apexlcd
cargo build --release --locked
sudo install -Dm755 target/release/apexlcd /usr/bin/apexlcd
sudo install -Dm644 70-apexlcd.rules /usr/lib/udev/rules.d/70-apexlcd.rules
sudo install -Dm644 apexlcd.service /usr/lib/systemd/user/apexlcd.service
```

### Setup

For the udev rule to take effect, reload the rules after installing, then unplug the keyboard and plug it back in:

```sh
sudo udevadm control --reload
```

Then start the service as your normal user (without `sudo`):

```sh
systemctl --user daemon-reload
systemctl --user enable --now apexlcd.service
```

### Blinking colon

With `--blink`, the colon in the time blinks once per second. To enable it for the service, run `systemctl --user edit apexlcd.service` and add:

```ini
[Service]
ExecStart=
ExecStart=/usr/bin/apexlcd --blink
```

Then restart the service:

```sh
systemctl --user restart apexlcd.service
```

### Running without D-Bus

apexlcd uses the D-Bus session bus only to detect whether the screen is locked. With `--no-dbus` it runs without a session bus, but the clock then stays visible while the screen is locked:

```sh
apexlcd --no-dbus
```

The switch can be combined with `--blink`. libdbus must still be installed.

## Troubleshooting

To see the service's messages:

```sh
journalctl --user -u apexlcd.service
```

| Message | Cause |
| --- | --- |
| `No SteelSeries Apex Pro found` | Keyboard not connected, or a different model |
| `Cannot access the keyboard` | udev rule missing or not yet in effect, see [Setup](#setup) |
| `Cannot access the D-Bus session bus` | Program is running outside a user session, see [Running without D-Bus](#running-without-d-bus) |

If the keyboard is unplugged, the program exits with an error. The service then retries every 5 seconds.

If the clock stays visible while the screen is locked, your desktop environment probably doesn't provide `org.freedesktop.ScreenSaver` on the D-Bus session bus. Without that service, the screen counts as unlocked.

## Development

The tests don't need a keyboard. With `--nocapture` they also print the rendered image as a text preview:

```sh
cargo test -- --nocapture
```

The format and fonts are hardcoded (`render` in `src/main.rs`); there is no configuration file.

## License

[MIT](LICENSE)
