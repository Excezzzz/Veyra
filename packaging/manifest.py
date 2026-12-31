#!/usr/bin/env python3
"""Offline verification and signing for a single Veyra release directory."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import stat
import subprocess
import tempfile

MANIFEST = "SHA256SUMS"
SIGNATURE = MANIFEST + ".sig"


def regular(path):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    stream = os.fdopen(fd, "rb")
    if not stat.S_ISREG(os.fstat(fd).st_mode):
        stream.close()
        raise ValueError(f"Expected regular file {path.name}")
    return stream


def check(directory, version, signed):
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        raise ValueError("Invalid version")
    base = f"veyra-{version}"
    required = {base + "-linux-x86_64.tar.gz", base + "-source.tar.gz",
                f"veyra_{version}-1_amd64.deb"}
    optional = {base + "-windows-x64-wsl.exe", base + "-1.x86_64.rpm"}
    windows = {base + "-windows-x64.exe", base + "-windows-x64-setup.exe"}
    if tuple(map(int, version.split("."))) >= (1, 6, 0):
        required.update(windows)
    else:
        optional.update(windows)
    files = set(os.listdir(directory)) - {MANIFEST}
    if signed:
        files.discard(SIGNATURE)
    if not required <= files <= required | optional:
        raise ValueError("Unexpected or missing release files")
    with regular(directory / MANIFEST) as f:
        manifest = f.read(4097)
    lines = []
    for name in sorted(files):
        with regular(directory / name) as f:
            if not os.fstat(f.fileno()).st_size:
                raise ValueError("Empty artifact")
            digest = hashlib.file_digest(f, "sha256").hexdigest()
        lines.append(f"{digest}  {name}\n")
    if manifest != "".join(lines).encode("ascii"):
        raise ValueError("Manifest does not match the release")
    return manifest


def run(action, directory, version, trust):
    directory = directory.resolve(strict=True)
    trust = trust.resolve(strict=True)
    if trust.is_relative_to(directory):
        raise ValueError("Trust material must be outside the release")
    data = check(directory, version, action == "verify")
    cmd = ["/usr/bin/ssh-keygen", "-Y", action, "-f", str(trust), "-n", "veyra-release"]
    sig = directory / SIGNATURE
    if action == "verify":
        with regular(sig) as f:
            subprocess.run(cmd + ["-I", "veyra", "-s", f"/proc/self/fd/{f.fileno()}"],
                           pass_fds=(f.fileno(),), input=data, check=True)
    else:
        if trust.stat().st_mode & 0o077:
            raise ValueError("Signing key must be private")
        signature = subprocess.check_output(cmd, input=data)
        if check(directory, version, False) != data:
            raise ValueError("Release changed during signing")
        with tempfile.NamedTemporaryFile(dir=directory) as tmp:
            tmp.write(signature)
            tmp.flush()
            os.link(tmp.name, sig)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["sign", "verify"])
    parser.add_argument("directory", type=Path)
    parser.add_argument("version")
    parser.add_argument("trust", type=Path, help="External signing key or trusted allowed_signers file")
    args = parser.parse_args()
    try:
        run(args.action, args.directory, args.version, args.trust)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Release rejected. {error}\n")
