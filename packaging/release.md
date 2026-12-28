# Veyra for Linux

## Install

[Download your package](https://github.com/Excezzzz/Veyra/releases/tag/v1.5.10). Check the file against SHA256SUMS. Open a terminal in your downloads folder and run the command for your distribution.

**Debian 13 or Ubuntu 24.04**

```sh
sudo apt install ./veyra_1.5.10-1_amd64.deb
```

**Fedora 43**

```sh
sudo dnf install ./veyra-1.5.10-1.x86_64.rpm
```

**Finish setup** as your desktop user. The package places the application in `/usr/lib/veyra`. This step adds the launcher and user services.

```sh
bash /usr/lib/veyra/packaging/release-install.sh
systemctl --user daemon-reload
```

Open **Veyra** from the applications menu and [connect a server](../README.md#first-backup).

**Portable Linux archive** — install age, curl and the [desktop dependencies](#dependencies), then run these commands instead.

```sh
tar -xzf veyra-1.5.10-linux-x86_64.tar.gz
bash veyra/packaging/release-install.sh
systemctl --user daemon-reload
```

## Upgrade

To update the user installation automatically, enable both switches in **Settings → Appearance → Updates**. Quit from the tray and reopen Veyra after the download. This updates the binaries in ~/.local/bin. Use your package manager to update the system copy in /usr/lib/veyra.

### Manual upgrade

For upgrades wait for the backup job to finish, stop the user
scheduler, close the GUI, save previous user files and securely back up the
identity and configuration. The installer refuses existing destinations.
For an upgrade use the verified payload to replace the three binaries, icon, desktop entry and units from the new
payload. Keep the existing symlinks. Existing 1.5.7 and 1.5.8 workers remain compatible for collection. Upgrade a server worker to lift its restore size limit. Native package updates and removal leave
user copies untouched. To roll back restore the saved binaries, units and
desktop files, matching the worker across hosts, reload user systemd and
resume the previous scheduler state. Preserve keys, configuration and archives.

## Dependencies

Use one format on x86-64
Linux with glibc. Check `getconf GNU_LIBC_VERSION` against GLIBC_MIN in the
payload. Rebuild on an older target if necessary. The tar needs system
libraries and a desktop session with Wayland or X11, Vulkan drivers, fonts,
a file chooser portal and user systemd. For Arch install age, openssh,
iproute2, coreutils, sqlite, libxcb, libxkbcommon, libxkbcommon-x11,
wayland, vulkan-icd-loader, noto-fonts and the appropriate GPU driver.
