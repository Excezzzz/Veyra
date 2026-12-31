# Veyra

Back up Linux servers to your laptop over SSH. Choose files, schedule encrypted snapshots, and restore a single file or a configured service.

## Download

| Desktop | Ready to install |
| --- | --- |
| Windows 11 x64 | [Setup EXE](https://github.com/Excezzzz/Veyra/releases/download/v1.6.0/veyra-1.6.0-windows-x64-setup.exe) |
| Ubuntu 24.04 / Debian 13 | [DEB](https://github.com/Excezzzz/Veyra/releases/download/v1.6.0/veyra_1.6.0-1_amd64.deb) |
| Fedora 43 | [RPM](https://github.com/Excezzzz/Veyra/releases/download/v1.6.0/veyra-1.6.0-1.x86_64.rpm) |
| Other Linux x86-64 · glibc 2.39+ | [Portable tar.gz](https://github.com/Excezzzz/Veyra/releases/download/v1.6.0/veyra-1.6.0-linux-x86_64.tar.gz) |

**Windows** — run Setup, then open Veyra from Start. For a portable copy, download the [standalone EXE](https://github.com/Excezzzz/Veyra/releases/download/v1.6.0/veyra-1.6.0-windows-x64.exe). Remove Setup installations through **Installed apps**.

**Linux** — open the DEB or RPM in your software installer, then launch **Veyra** from the applications menu. [Other installation options](packaging/release.md#install).

[Uninstall Linux or a server node](packaging/release.md#uninstall) · [All releases and checksums](https://github.com/Excezzzz/Veyra/releases)

![Veyra showing backup activity, storage use and six demo servers](docs/overview.png)

## First backup

1. Verify the SSH host key and configure key-based login. Open **Connect server** and enter the server details. VPN is the default.
2. Choose **Docker** or **Native** (bubblewrap). Select files and click **Install and test**.
3. Save an offline copy of your recovery key. Restart Veyra and enable **Scheduled backups** in Settings.

## Updates

In **Settings → Updates**, choose **Check now** or enable automatic downloads. Open downloaded DEB and RPM updates in your package manager. On Windows and portable Linux, enable **Install automatically on next launch** to apply verified updates after exiting the tray. Veyra defers installation while a backup is running.

## Find a file

Open a snapshot. Press **Ctrl+L** to enter a path or **Ctrl+F** to search. **Export file** saves a plaintext copy locally. **Restore file to server** checks the destination and asks for confirmation before replacing anything.

![Browsing Rust source in a Veyra snapshot](docs/files.png)

Screenshots from Veyra on Linux with synthetic backups. Windows uses the same GPUI screens.

Keep recovery keys offline. Never include credentials, logs or backups in public issues. Report vulnerabilities privately.

[AGPL-3.0-only](LICENSE) · by [maltronic.dev](https://maltronic.dev)
