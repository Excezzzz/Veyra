#!/usr/bin/env bash
# Fresh, unprivileged user setup. No service activation or profile changes.
set -euo pipefail
cd "$(dirname "$0")/.."
if (( EUID == 0 )) || [[ $(uname -m) != x86_64 ]]; then
    echo "Run as a regular x86-64 Linux user." >&2
    exit 1
fi
read -r minimum < GLIBC_MIN
glibc=$(getconf GNU_LIBC_VERSION)
if ! printf '%s\n' "$minimum" "${glibc#glibc }" | sort -VC; then
    echo "Requires glibc >= $minimum" >&2
    exit 1
fi
# Match the worker's memory reserve without decrypting anything to disk.
available=$(stat -f -c '%a %S' /dev/shm)
read -r blocks block_size <<<"$available"
if (( blocks * block_size <= 512 * 1024 * 1024 )); then
    echo "Veyra needs more than 512 MiB free in /dev/shm plus room for the unpacked archive. For Docker tests use --shm-size=1g or larger." >&2
    exit 1
fi
bin="$HOME/.local/bin"
share="$HOME/.local/share"
units="$HOME/.config/systemd/user"
icon="$share/icons/hicolor/scalable/apps/veyra.svg"
desktop="$share/applications/statusnik-vault.desktop"
services=(statusnik-backup.service statusnik-vault.service veyra-scheduled.service)
for dest in "$bin"/{statusnik-backup,statusnik-sync,statusnik-vault,veyra} "$desktop" "$icon" "${services[@]/#/$units/}"; do
    if [[ -e "$dest" || -L "$dest" ]]; then
        echo "Existing installation at $dest. See packaging/release.md for upgrades." >&2
        exit 1
    fi
done
for tool in age age-keygen; do
    if [[ ! -x "$bin/$tool" ]]; then
        [[ ! -L "$bin/$tool" && ! -e "$bin/$tool" && -x /usr/bin/$tool ]] ||
            { echo "Install $tool first." >&2; exit 1; }
    fi
done
# Stage each file on its destination filesystem. A hard link publishes the
# complete file only if no other process has claimed its name.
umask 077
staged=()
destinations=()
cleanup() {
    local status=$? i
    for i in "${!staged[@]}"; do
        if (( status != 0 )) && [[ -e "${destinations[i]}" || -L "${destinations[i]}" ]] &&
           [[ $(stat -c '%d:%i' -- "${staged[i]}") == "$(stat -c '%d:%i' -- "${destinations[i]}")" ]]; then
            rm -f -- "${destinations[i]}"
        fi
        rm -f -- "${staged[i]}"
    done
}
trap cleanup EXIT
stage() {
    local tmp
    mkdir -p -- "${3%/*}"
    tmp=$(mktemp "${3%/*}/.veyra-install.XXXXXXXX")
    staged+=("$tmp")
    destinations+=("$3")
    if [[ "$1" == link ]]; then
        ln -sfT -- "$2" "$tmp"
    else
        install -m "$1" -- "$2" "$tmp"
    fi
}
for tool in statusnik-backup statusnik-sync statusnik-vault; do
    stage 755 "bin/$tool" "$bin/$tool"
done
stage 644 ui/mark.svg "$icon"
stage 644 packaging/statusnik-vault.desktop "$desktop"
for unit in "${services[@]}"; do stage 644 "packaging/$unit" "$units/$unit"; done
for tool in age age-keygen; do
    [[ -x "$bin/$tool" ]] || stage link "/usr/bin/$tool" "$bin/$tool"
done
stage link statusnik-backup "$bin/veyra"
for i in "${!staged[@]}"; do ln -PT -- "${staged[i]}" "${destinations[i]}"; done
echo "Run systemctl --user daemon-reload. Follow README.md before enabling scheduling."
