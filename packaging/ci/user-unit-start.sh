#!/usr/bin/env bash
# Starts /usr/bin/true under a unit file's hardening block to check user-manager start in CI.
set -euo pipefail

usage_exit=2
wrong_host_exit=1
probe_unit=pods-hardening-probe
control_command=(unshare --user --map-root-user true)
# The test points this at a fixture file; the read path is printed so an override shows in the log.
userns_sysctl=${USER_UNIT_START_USERNS_FILE:-/proc/sys/kernel/apparmor_restrict_unprivileged_userns}

if [[ ${GITHUB_ACTIONS:-} != true ]]; then
    printf 'user-unit-start: refusing to run outside GitHub Actions (StateDirectory writes under the state home)\n' >&2
    exit 1
fi

if (($# != 2)) || [[ $2 != restricted && $2 != unrestricted ]]; then
    printf 'Usage: packaging/ci/user-unit-start.sh UNIT_FILE restricted|unrestricted\n' >&2
    exit "$usage_exit"
fi

unit_file=$1
host_state=$2
if [[ $host_state == restricted ]]; then
    expected_restrict=1
else
    expected_restrict=0
fi
if [[ ! -f $unit_file || ! -r $unit_file ]]; then
    printf 'user-unit-start: cannot read unit file: %s\n' "$unit_file" >&2
    exit 1
fi

uid=$(id -u)
export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/run/user/$uid}

# Sample input: "[Service]", "UMask=0077", "ReadWritePaths=%t", "# note", "; note", "LimitCORE=0", "[Install]".
properties=()
in_service=false
in_block=false
while IFS= read -r line || [[ -n $line ]]; do
    case $line in
        '[Service]')
            in_service=true
            in_block=false
            continue
            ;;
        '['*)
            in_service=false
            in_block=false
            continue
            ;;
    esac
    if [[ $in_service != true ]]; then
        continue
    fi
    case $line in
        ''|'#'*|';'*) continue ;;
        UMask=*) in_block=true ;;
    esac
    if [[ $in_block == true ]]; then
        properties+=(-p "${line//%t/$XDG_RUNTIME_DIR}")
    fi
done < "$unit_file"

if ((${#properties[@]} == 0)); then
    printf 'user-unit-start: no hardening block starting at UMask= in [Service] of %s\n' "$unit_file" >&2
    exit 1
fi

printf 'host_state=%s\n' "$host_state"
if [[ -r $userns_sysctl ]]; then
    restrict=$(< "$userns_sysctl")
    printf '%s=%s\n' "$userns_sysctl" "$restrict"
else
    restrict=absent
    printf '%s=absent\n' "$userns_sysctl"
fi
if [[ $restrict != "$expected_restrict" ]]; then
    printf 'user-unit-start: host state %s needs %s=%s, read %s\n' "$host_state" "$userns_sysctl" "$expected_restrict" "$restrict" >&2
    exit "$wrong_host_exit"
fi

if ! systemctl_version=$(systemctl --version); then
    printf 'user-unit-start: systemctl --version failed\n' >&2
    exit 1
fi
printf '%s\n' "${systemctl_version%%$'\n'*}"

user_unit="user@$uid.service"
user_unit_status=0
user_unit_state=$(systemctl is-active "$user_unit") || user_unit_status=$?
printf '%s=%s\n' "$user_unit" "${user_unit_state:-unknown}"
# is-active also exits 0 for a reloading unit, so the printed state decides.
if [[ $user_unit_state != active ]]; then
    printf 'user-unit-start: %s is not active (%s, exit %d)\n' "$user_unit" "${user_unit_state:-unknown}" "$user_unit_status" >&2
    exit 1
fi

# The start runs before the control, so a wrong guess about the control never hides the start's result.
status=0
systemd-run --user --wait --collect "--unit=$probe_unit" "${properties[@]}" /usr/bin/true || status=$?
if ((status != 0)); then
    printf 'user-unit-start: %s failed to start (exit %d)\n' "$unit_file" "$status" >&2
else
    printf 'user-unit-start: %s started (exit 0)\n' "$unit_file" >&2
fi

control_status=0
"${control_command[@]}" || control_status=$?
printf 'user-unit-start: control %s exited %d\n' "${control_command[*]}" "$control_status" >&2

if [[ $host_state == restricted ]] && ((control_status == 0)); then
    printf 'user-unit-start: host is not restricted: the control was given capabilities in a new user namespace, so the start proved nothing\n' >&2
    exit "$wrong_host_exit"
fi
if [[ $host_state == unrestricted ]] && ((control_status != 0)); then
    printf 'user-unit-start: host is not unrestricted: the control was refused in a new user namespace, so the start proved nothing\n' >&2
    exit "$wrong_host_exit"
fi
exit "$status"
