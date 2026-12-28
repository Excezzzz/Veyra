# Veyra

Back up Linux servers to your laptop over SSH. Choose files, schedule encrypted snapshots, and restore a single file or a configured service.

## Download

| Desktop | Ready to install |
| --- | --- |
| Windows 11 x64 | [Portable EXE · beta](https://github.com/Excezzzz/Veyra/releases/download/v1.6.0-beta.8/veyra-1.6.0-beta.8-windows-x64.exe) |
| Ubuntu 24.04 / Debian 13 | [DEB](https://github.com/Excezzzz/Veyra/releases/download/v1.5.9/veyra_1.5.9-1_amd64.deb) |
| Fedora 43 | [RPM](https://github.com/Excezzzz/Veyra/releases/download/v1.5.9/veyra-1.5.9-1.x86_64.rpm) |
| Other Linux x86-64 · glibc 2.39+ | [Portable tar.gz](https://github.com/Excezzzz/Veyra/releases/download/v1.5.9/veyra-1.5.9-linux-x86_64.tar.gz) |

**Windows** — check the download, move the EXE to a permanent folder and open it.

**Linux** — [install the package and finish user setup](packaging/release.md#install).

[All releases and checksums](https://github.com/Excezzzz/Veyra/releases)

![Veyra showing backup activity, storage use and six demo servers](docs/overview.png)

## First backup

1. Verify the SSH host key and configure key-based login. Open **Connect server** and enter the server details. VPN is the default.
2. Choose **Docker** or **Native** (bubblewrap). Select files and click **Install and test**.
3. Save an offline copy of your recovery key. Restart Veyra and enable **Scheduled backups** in Settings.

## Updates

In **Settings → Appearance → Updates**, choose **Check now** or enable automatic downloads. Veyra verifies the signature and checksum before showing the file. Install it when your backups have finished.

## Find a file

Open a snapshot. Press **Ctrl+L** to enter a path or **Ctrl+F** to search. **Export file** saves a plaintext copy locally. **Restore file to server** checks the destination and asks for confirmation before replacing anything.

![Browsing Rust source in a Veyra snapshot](docs/files.png)

Screenshots from Veyra on Linux with synthetic backups. Windows uses the same GPUI screens.

Keep recovery keys offline. Never include credentials, logs or backups in public issues. Report vulnerabilities privately.

[AGPL-3.0-only](LICENSE) · [maltronic.dev](https://maltronic.dev)
