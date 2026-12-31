#!/usr/bin/env python3
"""Build x86-64 packages offline from reviewed release artifacts."""
import hashlib
import ipaddress
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
SCREENSHOTS = {'docs/files.png': 'd45a68099651c69652c84b9d49fcca1caa20e1a65fca6717df489ae03e53e2a1', 'docs/overview.png': '97f75450ec1a91969defc55215c541a7db564d90da89d59d51e5a49a18a13ea3'}
ASSETS = (
    *SCREENSHOTS,
    "packaging/uninstall.sh", "packaging/release-install.sh", "packaging/veyra-scheduled.service",
    "LICENSE", "README.md", "vendor/zbus/LICENSE", "ui/mark.svg", "packaging/release.md",
    "packaging/statusnik-vault.desktop", "packaging/statusnik-backup.service",
    "packaging/statusnik-vault.service",
)
SOURCE = ASSETS + (
    "worker/.gitignore", ".gitignore", "packaging/zbus.sha256", "packaging/manifest.py", "packaging/isolate.sh",
    "windows/setup.nsi", "windows/build.rs", "windows/worker.sha256", "windows/src/connect.rs", "windows/Cargo.toml", "windows/Cargo.lock", "windows/src/main.rs", "windows/src/backup.rs", "windows/src/store.rs", "windows/src/ui.rs", "windows/src/browse.rs", "windows/src/documents.rs", "windows/src/history.rs", "windows/src/restore.rs", "windows/src/sources.rs", "windows/src/tray.rs", "windows/src/batch.rs", "windows/src/locale.rs", "windows/src/motion.rs", "windows/src/native.rs", "windows/src/task.rs", "windows/src/plans.rs", "src/privacy.rs",
    "packaging/release-wsl.rs", "Cargo.lock", "Cargo.toml", "build.sh", "packaging/release.py",
    "src/archive.rs", "src/spool.rs", "src/update.rs", "src/bin/statusnik-sync.rs", "src/catalog.rs",
    "src/live.rs", "src/document.rs", "src/media.rs", "src/tray.rs", "src/places.rs", "src/recovery.rs", "src/explorer.rs", "src/desktop.rs", "src/main.rs", "src/nodes.rs", "src/sync.rs", "src/setup.rs", "src/schedule.rs",
    "worker/Cargo.lock", "worker/Cargo.toml", "worker/build.sh",
    "worker/src/filter.rs", "worker/src/main.rs", "worker/src/onboard.rs", "worker/src/presets.rs", "worker/src/remote.rs",
    "worker/src/restore.rs", "worker/src/transport.rs",
)
BINS = (
    "target/release/statusnik-vault", "target/release/statusnik-sync",
    "target/worker/x86_64-unknown-linux-gnu/release/statusnik-backup",
)
PRIVATE = re.compile(
    rb"/home/[\w.-]+/|AGE-SECRET-KEY-1[A-Z0-9]{20,}|age1[a-z0-9]{55,}|"
    rb"-----BEGIN [ A-Z]*PRIVATE KEY-----\s+[A-Za-z0-9+/]{20,}|"
    rb"(?:xox[baprs]-|glpat-|sk-proj-|sk_live_)[a-zA-Z0-9_-]{20,}|"
    rb"(?:AKIA|ASIA)[A-Z0-9]{16}|eyJ[\w-]{15,}\.[\w-]{10,}\.[\w-]{10,}|"
    rb"ssh-(?:rsa|ed25519) AAAA|github_pat_[\w]{20,}|gh[pousr]_[\w]{20,}"
)


def run(*args, cwd=None):
    return subprocess.check_output(args, cwd=cwd, text=True)


def stage(name, dest):
    path = ROOT / name
    if path.resolve() != path or not path.is_file():
        sys.exit(f"Missing, symlinked or irregular input: {name}")
    data = path.read_bytes()
    # The Rust linker can concatenate the preview detector with unrelated
    # encoding/locale labels. Only exempt this complete match in the GUI.
    labels = b"sk-proj-" + b"Terminal" + b"UTF-16BE" + b"TERTIARY"
    if any(name != BINS[0] or m.group() != labels for m in PRIVATE.finditer(data)):
        sys.exit(f"Possible private material in {name}")
    if name in SCREENSHOTS:
        if hashlib.sha256(data).hexdigest() != SCREENSHOTS[name]:
            sys.exit(f"Review screenshot before packaging: {name}")
    elif name not in BINS:
        data.decode("utf8")
        if name.endswith(".rs") and re.search(
            rb"#\s*\[\s*(?:test\b|ignore\b|cfg\([^]]*\btest\b|\w+::test\b)", data
        ):
            sys.exit(f"Non-production Rust code in {name}")
        addresses = data
        if name == "windows/setup.nsi":
            addresses = re.sub(rb'(?m)^VIProductVersion "[0-9]+(?:\.[0-9]+){3}"$', b"", data)
        for address in re.findall(rb"(?<![\d.])(?:\d{1,3}\.){3}\d{1,3}(?![\d.])", addresses):
            try:
                ip = ipaddress.IPv4Address(address.decode())
            except ValueError:
                continue  # e.g. four-part dependency version
            if name in {"vendor/zbus/src/address/mod.rs", "vendor/zbus/src/connection/mod.rs",
                        "vendor/zbus/src/win32.rs"} and ip.is_loopback:
                continue
            if ip not in ipaddress.IPv4Network("192.0.2.0/24"):
                sys.exit(f"Review address in {name}")
        if b"\0" in data:
            sys.exit(f"Review binary data in {name}")
    elif data[:6] != b"\x7fELF\x02\x01" or data[18:20] != b"\x3e\x00":
        sys.exit(f"Expected x86-64 ELF: {name}")
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_bytes(data)
    dest.chmod(0o755 if name in BINS or name.endswith((".sh", ".py")) else 0o644)


def archive(root, output, member):
    run("tar", "--sort=name", "--owner=0", "--group=0", "--numeric-owner",
        "--mtime=@0", "-czf", output, "-C", root, member)


def deb(tmp, out, version, glibc):
    (tmp / "debian-binary").write_text("2.0\n")
    (tmp / "control").write_text(f"""Package: veyra
Version: {version}-1
Architecture: amd64
Maintainer: Veyra <maintainer@example.invalid>
Depends: libc6 (>= {glibc}), libgcc-s1, libsqlite3-0, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libvulkan1, systemd, dbus-user-session, fonts-dejavu-core, openssh-client, iproute2, coreutils, age, curl, ca-certificates
Suggests: bubblewrap, poppler-utils, libarchive-tools, librsvg2-bin
Description: Veyra encrypted backup tools for user sessions
 Open Veyra from the applications menu or run veyra for the CLI.
""")
    archive(tmp, tmp / "control.tar.gz", "control")
    archive(tmp / "pkg", tmp / "data.tar.gz", "usr")
    run("ar", "rcD", out / f"veyra_{version}-1_amd64.deb",
        "debian-binary", "control.tar.gz", "data.tar.gz", cwd=tmp)


def rpm(tmp, out, version, glibc):
    if not shutil.which("rpmbuild"):
        print("Skipping RPM (rpmbuild unavailable)")
        return
    spec = tmp / "veyra.spec"
    # Preserve the exact worker hash used by SSH preflight.
    spec.write_text(f"""%global debug_package %{{nil}}
%global __os_install_post %{{nil}}
%global _build_id_links none
Name: veyra
Version: {version}
Release: 1
Summary: Veyra encrypted backup tools for user sessions
License: AGPL-3.0-only
BuildArch: x86_64
Requires: glibc >= {glibc}
Requires: systemd dbus-daemon dejavu-sans-fonts openssh-clients iproute coreutils age curl ca-certificates vulkan-loader libwayland-client libxkbcommon-x11 libxcb sqlite-libs

%description
Open Veyra from the applications menu or run veyra for the CLI.

%install
mkdir -p "%{{buildroot}}"
cp -a "%{{_topdir}}/pkg/usr" "%{{buildroot}}/"

touch "%{{buildroot}}/usr/lib/veyra/rpm"

%files
/usr/lib/veyra
/usr/bin/veyra
/usr/share/applications/statusnik-vault.desktop
/usr/share/icons/hicolor/scalable/apps/veyra.svg
/usr/share/licenses/veyra
/usr/lib/systemd/user/statusnik-backup.service
/usr/lib/systemd/user/statusnik-vault.service
/usr/lib/systemd/user/veyra-scheduled.service
""")
    run("rpmbuild", "--define", "_buildhost reproducible.invalid",
        "--define", "_binary_payload w3.zstdio", "--define", f"_dbpath {tmp}/rpmdb", "--define", f"_topdir {tmp}", "-bb", spec)
    (package,) = (tmp / "RPMS").glob("*/*.rpm")
    shutil.copyfile(package, out / package.name)


def build(tmp, out):
    src = tmp / "source"
    for name in SOURCE:
        stage(name, src / name)
    for line in (src / "packaging/zbus.sha256").read_text().splitlines():
        digest, name = line.split("  ", 1)
        if not re.fullmatch(r"vendor/zbus/[a-zA-Z0-9_./-]+", name) or ".." in name:
            sys.exit("Invalid zbus source path")
        dest = src / name
        stage(name, dest)
        if hashlib.sha256(dest.read_bytes()).hexdigest() != digest:
            sys.exit(f"Review changes in {name}")
    version = tomllib.loads((src / "Cargo.toml").read_text())["package"]["version"]
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        sys.exit("Expected numeric release version")
    base = f"veyra-{version}"
    src.rename(tmp / base)
    archive(tmp, out / f"{base}-source.tar.gz", base)
    payload = tmp / "pkg/usr/lib/veyra"
    for name in ASSETS:
        dest = payload / name
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(tmp / base / name, dest)
    versions = []
    for name in BINS:
        dest = payload / "bin" / Path(name).name
        stage(name, dest)
        versions += re.findall(r"GLIBC_(\d+\.\d+(?:\.\d+)?)", run("readelf", "-V", dest))
    glibc = max(versions, key=lambda v: tuple(map(int, v.split("."))))
    (payload / "GLIBC_MIN").write_text(glibc + "\n")
    archive(payload.parent, out / f"{base}-linux-x86_64.tar.gz", "veyra")
    if os.getenv("VEYRA_BUILD_WSL") == "1":
        exe = out / f"{base}-windows-x64-wsl.exe"
        subprocess.run([os.environ.get("WSL_RUSTC", "rustc"), "--edition=2024",
                        "--target=x86_64-pc-windows-gnu", "-Cstrip=symbols", "-O",
                        f"--remap-path-prefix={tmp}=/release",
                        f"--remap-path-prefix={Path.home()}=/build",
                        tmp / base / "packaging/release-wsl.rs", "-o", exe],
                       env=dict(os.environ, VEYRA_BUNDLE=str(out / f"{base}-linux-x86_64.tar.gz")),
                       check=True)
        if PRIVATE.search(exe.read_bytes()):
            sys.exit("Review Windows bootstrap")
    # Native packages own all launchers and units. Only the tarball needs an installer.
    usr = tmp / "pkg/usr"
    for name in list(payload.iterdir()):
        if name.name != "bin":
            shutil.rmtree(name) if name.is_dir() else name.unlink()
    for source, target in [
        ("ui/mark.svg", "share/icons/hicolor/scalable/apps/veyra.svg"),
        ("LICENSE", "share/licenses/veyra/LICENSE"),
        ("vendor/zbus/LICENSE", "share/licenses/veyra/zbus-LICENSE"),
    ]:
        stage(source, usr / target)
    stage("packaging/uninstall.sh", payload / "uninstall.sh")
    (usr / "bin").mkdir()
    (usr / "bin/veyra").symlink_to("../lib/veyra/bin/statusnik-backup")
    desktop = usr / "share/applications/statusnik-vault.desktop"
    desktop.parent.mkdir(parents=True)
    desktop.write_text((tmp / base / "packaging/statusnik-vault.desktop").read_text()
                       .replace("Exec=statusnik-vault", "Exec=/usr/lib/veyra/bin/statusnik-vault"))
    units = usr / "lib/systemd/user"
    units.mkdir(parents=True)
    for service in (tmp / base / "packaging").glob("*.service"):
        (units / service.name).write_text(service.read_text().replace("%h/.local/bin/", "/usr/lib/veyra/bin/"))
    deb(tmp, out, version, glibc)
    rpm(tmp, out, version, glibc)
    lines = [f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.name}\n"
             for p in sorted(out.iterdir())]
    (out / "SHA256SUMS").write_text("".join(lines))
    print(run("sha256sum", "-c", "SHA256SUMS", cwd=out), end="")


if __name__ == "__main__":
    if "VEYRA_SIGNING_KEY" in os.environ:
        sys.exit("Remove VEYRA_SIGNING_KEY and sign separately with manifest.py")
    if len(sys.argv) != 2:
        sys.exit("Usage: python3 packaging/release.py NEW_OUTPUT_DIRECTORY")
    output = Path(sys.argv[1]).resolve()
    if output.is_relative_to(ROOT) or output.exists():
        sys.exit("Choose a new directory outside the project")
    os.umask(0o022)
    with tempfile.TemporaryDirectory(dir=output.parent) as work:
        tmp = Path(work).resolve()
        staging = tmp / "out"
        staging.mkdir(mode=0o700)
        build(tmp, staging)
        staging.rename(output)
