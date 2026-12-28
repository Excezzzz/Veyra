// Windows x64 bootstrap for WSLg. All Linux files come from the embedded release.
use std::io::{self, Write};
use std::process::{Command, Stdio};

const INSTALL: &str = r#"set -eu
umask 077
cd "$HOME"
test "$(id -u)" != 0
test -n "${WAYLAND_DISPLAY:-}${DISPLAY:-}" || { echo 'Start WSLg first.' >&2; exit 1; }
d=$(mktemp -d "$HOME/.veyra-setup.XXXXXXXX")
trap 'rm -rf -- "$d"' EXIT
tar -xzf - -C "$d"
bash "$d/veyra/packaging/release-install.sh"
systemctl --user daemon-reload
"#;
fn run() -> io::Result<()> {
    let wsl = std::path::PathBuf::from(
        std::env::var_os("SystemRoot").ok_or(io::Error::other("Missing SystemRoot"))?,
    )
    .join("System32/wsl.exe");
    println!("Veyra for WSL2 x64. Requires WSLg, systemd, age and the Linux desktop dependencies.");
    println!(
        "Type INSTALL for a fresh installation in the default Linux distribution, or press Enter to launch."
    );
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    match line.trim() {
        "INSTALL" => {
            let mut child = Command::new(&wsl)
                .args(["--exec", "/bin/bash", "-c", INSTALL])
                .stdin(Stdio::piped())
                .spawn()?;
            let result = child
                .stdin
                .take()
                .unwrap()
                .write_all(include_bytes!(env!("VEYRA_BUNDLE")));
            let status = child.wait()?;
            if !status.success() {
                return Err(io::Error::other("WSL installation failed"));
            }
            result?;
        }
        "" => (),
        _ => return Err(io::Error::other("Cancelled")),
    }
    let status = Command::new(wsl)
        .args([
            "--exec",
            "/bin/bash",
            "-c",
            r#"exec "$HOME/.local/bin/statusnik-vault""#,
        ])
        .status()?;
    if !status.success() {
        return Err(io::Error::other("Cannot start Veyra inside WSLg"));
    }
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("{e}. Press Enter to close.");
        let _ = io::stdin().read_line(&mut String::new());
        std::process::exit(1)
    }
}
