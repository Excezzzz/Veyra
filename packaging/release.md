# Veyra for Linux

## Install

[Download your package](https://github.com/Excezzzz/Veyra/releases/tag/v1.5.13). and open the DEB or RPM in your software installer. Launch **Veyra** from the applications menu and [connect a server](../README.md#first-backup). The CLI is available as `veyra`. Scheduled backups stay off until enabled in Settings.

If you prefer the terminal, choose one command below.

**Debian 13 or Ubuntu 24.04**

```sh
sudo apt install ./veyra_1.5.13-1_amd64.deb
```

**Fedora 43**

```sh
sudo dnf install ./veyra-1.5.13-1.x86_64.rpm
```

**Portable Linux archive** — install age, curl and the [desktop dependencies](#dependencies), then run these commands instead.

```sh
tar -xzf veyra-1.5.13-linux-x86_64.tar.gz
bash veyra/packaging/release-install.sh
systemctl --user daemon-reload
```

## Upgrade

**DEB and RPM** — install the new package over the old version and reopen Veyra. The package manager owns the launcher, CLI and user service definitions. Removing the package preserves your keys, configuration and backups.

**Earlier user installs** — a launcher or service in your home directory can take precedence over a system package. Keep using the built-in updater for that installation. Installing a package leaves your user files untouched.

**Portable Linux** — enable both switches in **Settings → Updates**. Quit from the tray and reopen Veyra after the download.

## Uninstall

Quit Veyra from the tray and wait for active jobs to finish. Run the command for your installation as the original user. The script previews the changes and asks for confirmation.

- **DEB or RPM** — remove Veyra in your software manager, or run `bash /usr/lib/veyra/uninstall.sh package`.
- **Portable** — run `bash veyra/packaging/uninstall.sh portable` from the extracted archive.
- **Server** — disable scheduled backups for that node first. Copy [uninstall.sh](uninstall.sh) to the server and run `bash uninstall.sh node NAME` as the SSH user, replacing NAME with the node alias. The script removes the worker and moves the node profile and presets into a private recovery directory. Shared Docker images and system tools stay in place.

Keys, client profiles and backups are preserved. Package removal affects all users. Other users should disable scheduling before removal.

## Dependencies

Use one format on x86-64
Linux with glibc. Check `getconf GNU_LIBC_VERSION` against GLIBC_MIN in the
payload. Rebuild on an older target if necessary. The tar needs system
libraries and a desktop session with Wayland or X11, Vulkan drivers, fonts,
a file chooser portal and user systemd. For Arch install age, openssh,
iproute2, coreutils, sqlite, libxcb, libxkbcommon, libxkbcommon-x11,
wayland, vulkan-icd-loader, noto-fonts and the appropriate GPU driver.
