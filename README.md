# Veyra

Back up Linux servers to your laptop over SSH. Choose files, schedule encrypted snapshots, and restore a single file or a configured service.

![Veyra showing backup activity, storage use and six demo servers](docs/overview.png)

## First backup

1. [Install Veyra](packaging/release.md) on Linux x86-64. Windows x64 beta runs natively and supports node setup, scheduled backups, local export and server recovery.
2. Verify the server’s SSH host key and set up key-based login. In **Connect server**, enter the SSH alias and IP address. VPN is the default.
3. Choose **Docker** or **Native** (bubblewrap). Select the files and click **Install and test**. The trial needs over 20 GiB free on the laptop.
4. Save an offline copy of `~/.config/statusnik-backup/identity`. Restart Veyra and enable **Scheduled backups** in Settings.

## Find a file

Open a snapshot. Press **Ctrl+L** to enter a path or **Ctrl+F** to search. **Export file** saves a plaintext copy locally. **Restore file to server** checks the destination and asks for confirmation before replacing anything.

![Browsing Rust source in a Veyra snapshot](docs/files.png)

Screenshots from Veyra on Linux with synthetic backups. Windows uses the same GPUI screens.

Keep recovery keys offline. Never include credentials, logs or backups in public issues. Report vulnerabilities privately.

[AGPL-3.0-only](LICENSE) · [maltronic.dev](https://maltronic.dev)
