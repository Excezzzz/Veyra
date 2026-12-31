#!/usr/bin/env bash
# Package reviewed build outputs without the user's home, agent, or network.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd -P)
out=$(realpath -m "${1:?new release directory required}")
parent=$(dirname "$out")
[[ "$out" != "$root" && "$out" != "$root/"* && ! -e "$out" && ! -L "$out" ]]
if [[ -e "$root/.git" ]]; then
    git -C "$root" diff --quiet HEAD -- || {
        echo "Commit or set aside local edits before packaging." >&2
        exit 1
    }
fi
umask 077
stage=$(mktemp -d "$parent/.veyra.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
mounts=()
if [[ -n ${VEYRA_TOOLS:-} ]]; then
    mounts+=(--ro-bind "$VEYRA_TOOLS" /tools --setenv RPM_CONFIGDIR /tools/lib/rpm)
fi
if [[ -n ${VEYRA_WINDOWS_TOOLCHAIN:-} ]]; then
    mounts+=(--ro-bind "$VEYRA_WINDOWS_TOOLCHAIN" /rust --setenv VEYRA_BUILD_WSL 1 --setenv WSL_RUSTC /rust/bin/rustc)
fi
/usr/bin/bwrap --unshare-all --die-with-parent --new-session --clearenv \
    --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/bin /sbin \
    --symlink usr/lib /lib --symlink usr/lib /lib64 --proc /proc --dev /dev \
    --tmpfs /tmp --dir /tmp/home --setenv HOME /tmp/home --setenv LC_ALL C.UTF-8 \
    --setenv PATH /tools/bin:/usr/bin --setenv LD_LIBRARY_PATH /tools/lib:/rust/lib \
    --ro-bind "$root" /source --bind "$stage" /out --chdir /source \
    "${mounts[@]}" /usr/bin/python3 -I packaging/release.py /out/artifacts
mv -Tn "$stage/artifacts" "$out"
test ! -e "$stage/artifacts"
