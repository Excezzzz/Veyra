#!/usr/bin/env bash
# Run as the account that installed Veyra. No recursive deletion.
set -euo pipefail
export PATH=/usr/bin:/bin LC_ALL=C
umask 077
die() { echo "$*" >&2; exit 1; }
usage() { die "Usage: bash uninstall.sh package|portable|node NAME [--yes]"; }
mode=${1:-}
[[ $# -gt 0 ]] || usage
shift
[[ $HOME == /* && $HOME != / && -d $HOME && -O $HOME ]] || die "Invalid home directory"
cd "$HOME"
base=.config/statusnik-backup
bin=.local/bin
units=.config/systemd/user
files=()
keep=()
check_path() {
    local path=$1
    while [[ $path != . ]]; do
        [[ ! -L $path ]] || die "Refusing symbolic link: $path"
        path=$(dirname -- "$path")
    done
}
add_file() {
    check_path "$1"
    if [[ -e $1 ]]; then
        [[ -f $1 && -O $1 ]] || die "Unexpected file: $1"
        files+=("$1")
    fi
}
case $mode in
    package)
        (( EUID != 0 )) || die "Run as your desktop user. The package manager will request authorization."
        [[ -x /usr/lib/veyra/bin/statusnik-vault ]] || { echo "Package absent."; exit 0; }
        manager=(apt remove veyra)
        if [[ -f /usr/lib/veyra/rpm ]]; then manager=(dnf remove --noautoremove veyra); fi
        echo "Remove system package for all users via ${manager[*]}."
        ;;
    portable|node)
        if [[ $mode == node ]]; then
            host=${1:-}
            [[ $host =~ ^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,62}$ && $host != *..* ]] || usage
            shift
            profile=$base/nodes/$host.json
            preset=.config/statusnik-vault/presets.json
            check_path "$profile"
            check_path "$preset"
            if [[ ! -e $profile && ! -e $bin/statusnik-backup ]]; then echo "Node absent."; exit 0; fi
            [[ ! -e $base/identity && ! -e $bin/statusnik-vault ]] || die "Client detected. Refusing node removal."
            profiles=("$base"/nodes/*.json)
            [[ ${#profiles[@]} == 1 && ${profiles[0]} == "$profile" && -f $profile && -f $preset ]] || die "Expected exactly one matching server profile."
            grep -Eq '"host"[[:space:]]*:[[:space:]]*"'"${host//./\\.}"'"' "$preset" || die "Preset host mismatch"
            [[ -O $profile && -O $preset ]] || die "Unexpected profile owner"
            keep=("$profile" "$preset")
            add_file .config/statusnik-vault/presets.lock
            echo "Retire node $host. Save its profile and presets in a private directory under $base."
        else
            (( EUID != 0 )) || die "Run as your desktop user."
            [[ -f $bin/statusnik-vault ]] || { echo "Portable client absent."; exit 0; }
            [[ ! -f .config/statusnik-vault/presets.json ]] || die "Server detected. Refusing client removal."
            [[ $(readlink "$bin/veyra") == statusnik-backup ]] || die "Unknown CLI link."
            for tool in age age-keygen; do
                if [[ $(readlink "$bin/$tool" || :) == "/usr/bin/$tool" ]]; then
                    echo "Keeping shared $tool link."
                fi
            done
            add_file .local/share/applications/statusnik-vault.desktop
            add_file .local/share/icons/hicolor/scalable/apps/veyra.svg
            for name in statusnik-backup statusnik-vault veyra-scheduled; do add_file "$units/$name.service"; done
            for name in statusnik-vault statusnik-sync; do
                add_file "$bin/$name"
                add_file "$bin/$name.veyra-previous"
            done
            files+=("$bin/veyra")
        fi
        add_file "$bin/statusnik-backup"
        add_file "$bin/statusnik-backup.veyra-previous"
        for path in "$bin"/.veyra-backup-????????????; do
            [[ -f $path ]] || continue
            hash=$(sha256sum <"$path")
            [[ $path != "$bin/.veyra-backup-${hash:0:12}" ]] || add_file "$path"
        done
        printf 'Remove %s\n' "${files[@]}"
        ;;
    *) usage ;;
esac
[[ $# == 0 || ( $# == 1 && $1 == --yes ) ]] || usage
echo "Backups, recovery keys, source data and shared dependencies are preserved."
if [[ $# == 0 ]]; then
    read -r -p "Type REMOVE to confirm: " answer || exit 1
    [[ $answer == REMOVE ]] || exit 1
fi
lock_if_present() {
    check_path "$1"
    if [[ -e $1 ]]; then
        [[ -f $1 && -O $1 ]] || die "Unexpected lock file"
        local fd
        exec {fd}<"$1"
        flock -n "$fd" || die "Veyra is busy. Quit the app and wait for jobs to finish."
    fi
}
lock_if_present "$base/job.lock"
if [[ $mode != node ]]; then
    lock_if_present "$base/window.lock"
    check_path "$units"
    if [[ $mode == portable || ! -e $units/statusnik-vault.service ]]; then
        if systemctl --user is-active --quiet statusnik-vault.service 2>/dev/null ||
           systemctl --user is-enabled --quiet statusnik-vault.service 2>/dev/null; then
            systemctl --user disable --now statusnik-vault.service
        fi
    fi
fi
if [[ $mode == package ]]; then
    sudo -- "${manager[@]}"
else
    if [[ $mode == node ]]; then
        lock_if_present .config/statusnik-vault/presets.lock
        saved=$(mktemp -d "$base/retired.XXXXXXXX")
        mkdir "$saved/nodes"
        cp -- "$profile" "$saved/nodes/"
        cp -- "$preset" "$saved/"
        echo "Saved settings in $HOME/$saved"
        rm -- "${keep[@]}"
    fi
    rm -f -- "${files[@]}"
    if [[ $mode == portable ]]; then
        link=$units/default.target.wants/statusnik-vault.service
        check_path "$units/default.target.wants"
        if [[ $(readlink "$link" || :) == "$HOME/$units/statusnik-vault.service" ]]; then
            rm -- "$link"
        fi
    fi
fi
if [[ $mode != node ]]; then
    desktop=${XDG_CONFIG_HOME:-$HOME/.config}/autostart/veyra.desktop
    gui="$HOME/$bin/statusnik-vault"
    if [[ $mode == package ]]; then gui=/usr/lib/veyra/bin/statusnik-vault; fi
    if [[ -f $desktop && ! -L $desktop && -O $desktop && ! -e $gui ]] &&
       grep -Fxq 'X-Veyra-Managed=true' "$desktop" &&
       grep -Fxq "Exec=\"$gui\" --tray" "$desktop"; then
        rm -- "$desktop"
    fi
    systemctl --user daemon-reload 2>/dev/null || true
fi
