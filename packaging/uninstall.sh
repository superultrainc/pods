#!/usr/bin/env bash
set -euo pipefail
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=packaging/common.sh
source "$here/common.sh"

purge=0
case ${1:-} in
    '') [[ $# == 0 ]] || fail 'unexpected argument' ;;
    --keep-keys|--purge)
        [[ $# == 1 ]] || fail 'use either --keep-keys or --purge'
        if [[ $1 == --purge ]]; then purge=1; fi
        ;;
    -h|--help) printf 'Usage: uninstall.sh [--keep-keys | --purge]\n'; exit 0 ;;
    *) fail 'usage: uninstall.sh [--keep-keys | --purge]' ;;
esac

setup_paths
state="$state_home/pods"
if ((purge)); then
    # Sample input: /usr/bin/pods is owned by pods 1.0.0-1
    if LC_ALL=C pacman -Q pods >/dev/null 2>&1 &&
        [[ $(LC_ALL=C pacman -Qo /usr/bin/pods 2>/dev/null) == '/usr/bin/pods is owned by pods '* ]]; then
        fail 'the pods package owns Pods on this machine. Remove it with omarchy pkg drop pods before purging its data'
    fi
    # A linked unit means another tool runs the daemon on this data, so the data stays.
    for path in "$unit" "${shadow_units[@]}"; do
        if [[ -L $path ]]; then
            fail "refusing to purge Pods data while another tool manages podsd.service at $path"
        fi
    done
    # A daemon that runs from a unit the installers did not write keeps using this data.
    if [[ ${PODS_SKIP_SERVICE:-0} != 1 ]] && systemctl --user is-active --quiet podsd.service; then
        # Sample input: /run/user/1000/systemd/user/podsd.service
        running=$(systemctl --user show -p FragmentPath --value podsd.service) || running=
        ours=0
        for path in "$unit" "${shadow_units[@]}"; do
            if [[ ! -L $running && $path -ef $running ]] && web_unit "$path"; then ours=1; fi
        done
        ((ours)) || fail "refusing to purge Pods data while podsd.service runs from ${running:-an unknown unit}, which is not the unit the installer writes"
    fi
    # Sample input: /home/user/.local/state/pods, returned by pods state-dir.
    if link_is "$bin_dir/pods" "$pods_link" && [[ -x $pods_link ]]; then
        state=$(timeout --kill-after=2s 2s "$bin_dir/pods" state-dir) || fail 'pods state-dir failed'
    fi
    [[ $state == /?* && $state != *$'\n'* ]] || fail "invalid state directory: $state"
    resolved=$(realpath -m -- "$state")
    [[ $resolved == "$home_real"/?* ]] || fail "refusing to purge state outside HOME: $state"
    if [[ -L $state ]]; then
        state_parent=$(realpath -m -- "$(dirname -- "$state")")
        [[ $state_parent == "$home_real" || $state_parent == "$home_real"/?* ]] ||
            fail "refusing to remove state link outside HOME: $state"
        fail "refusing to purge through a state link: $state"
    fi
    [[ ! -e $state || -d $state ]] || fail "refusing to purge a state path that is not a directory: $state"
fi

# The installers write plain unit files, so a linked unit (Home Manager makes one) belongs to another tool.
installed_units=()
for path in "$unit" "${shadow_units[@]}"; do
    if [[ -L $path ]]; then
        printf 'pods: leaving linked unit %s alone, as another tool manages it\n' "$path" >&2
    elif web_unit "$path"; then
        installed_units+=("$path")
    elif [[ -f $path ]]; then
        printf 'pods: leaving %s alone, as the installer did not write it\n' "$path" >&2
    fi
done
stopped=0
if ((${#installed_units[@]})); then
    if [[ ${PODS_SKIP_SERVICE:-0} != 1 ]]; then
        # Sample input: /home/user/.config/systemd/user/podsd.service
        fragment=$(systemctl --user show -p FragmentPath --value podsd.service)
        # Only a unit of ours that systemd actually uses is stopped, so a unit the user made above it keeps running.
        for path in "${installed_units[@]}"; do
            if [[ ! -L $fragment && $path -ef $fragment ]]; then
                if systemctl --user is-active --quiet podsd.service; then stopped=1; fi
                systemctl --user disable --now podsd.service
                break
            fi
        done
    fi
    rm -f -- "${installed_units[@]}"
    units daemon-reload
fi
# Sample input: podsd.service.before-package.1764500000123456789, a web unit setup-user moved aside.
for path in "$unit" "${shadow_units[@]}"; do
    for retired in "$path".before-package.*; do
        stamp=${retired#"$path".before-package.}
        if [[ -n $stamp && $stamp != *[!0-9]* ]] && web_unit "$retired"; then rm -- "$retired"; fi
    done
done
if link_is "$bin_dir/pods" "$pods_link"; then rm -- "$bin_dir/pods"; fi
if link_is "$bin_dir/pods-ctl" pods; then rm -- "$bin_dir/pods-ctl"; fi
for rc in "$HOME/.bashrc" "$HOME/.zshrc"; do
    remove_rc_block "$rc" || printf 'pods: could not update %s\n' "$rc" >&2
done
env_file="$config_home/environment.d/60-pods-path.conf"
fish_file="$config_home/fish/conf.d/pods.fish"
if [[ ! -L $env_file ]] && path_file "$env_file" "$path_env"; then rm -- "$env_file"; fi
if [[ ! -L $fish_file ]] && path_file "$fish_file" "$path_fish"; then rm -- "$fish_file"; fi

if [[ -L $plugin_link ]]; then
    target=$(realpath -m -- "$plugin_link")
    raw_target=$(readlink -- "$plugin_link")
    if [[ $target == "$app"/?* || $raw_target == "$app/current/plugin" ]]; then
        if command -v omarchy >/dev/null && ! omarchy plugin disable superwhisper.pods; then
            printf 'pods: could not disable the widget in the Omarchy shell\n' >&2
        fi
        rm -- "$plugin_link"
        if command -v omarchy-shell >/dev/null && ! omarchy-shell -q shell rescanPlugins; then
            printf 'pods: could not rescan plugins in the Omarchy shell\n' >&2
        fi
    fi
fi

if link_is "$gnome_link" "$gnome_target"; then
    if command -v gnome-extensions >/dev/null && ! gnome-extensions disable "$gnome_uuid"; then
        printf 'pods: could not disable %s in GNOME Shell\n' "$gnome_uuid" >&2
    fi
    rm -- "$gnome_link"
fi

if link_is "$plasma_link" "$plasma_target"; then rm -- "$plasma_link"; fi

removed_icons=0
for path in "$status_icons"/pods-{buds,pro,max}-symbolic.svg; do
    icon=${path##*/}
    if checksum_matches "$path" "$app/current/icons/$icon" || checksum_matches "$path" "$app/previous/icons/$icon"; then
        rm -- "$path"
        removed_icons=1
    fi
done
if ((removed_icons)); then refresh_icon_cache; fi

[[ $app == "$data_home"/pods/app && $data_home == /?* ]] || fail "invalid app directory: $app"
rm -rf -- "$app"
if ((stopped)); then rm -f -- "$runtime_real/pods.sock"; fi
if ((purge)); then
    if [[ -d $resolved && ! -L $resolved ]]; then rm -rf -- "$resolved"; fi
    settings="$config_home/pods"
    # The settings folder takes the state folder's guard: a real folder inside HOME, never a link.
    if [[ -d $settings && ! -L $settings && $settings == "$home_real"/?* ]]; then
        rm -rf -- "$settings"
    elif exists "$settings"; then
        printf 'pods: kept settings in %s, as it is a link or outside HOME\n' "$settings" >&2
    fi
    rmdir -- "$data_home/pods" 2>/dev/null || true
    printf 'Removed Pods and purged %s\n' "$resolved"
else
    printf 'Removed Pods. Kept state and pairing keys in %s\n' "$state"
fi
