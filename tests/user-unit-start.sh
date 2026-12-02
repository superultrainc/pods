#!/usr/bin/env bash
# Runs packaging/ci/user-unit-start.sh with stub systemctl and systemd-run inside its own fixture.
set -euo pipefail
shopt -s inherit_errexit
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
helper=$root/packaging/ci/user-unit-start.sh
shipped_unit=$root/packaging/systemd/podsd.service
fixture_parent=$(realpath -e -- "${TMPDIR:-/tmp}")
# A colon splits every PATH entry built from the fixture.
if [[ $fixture_parent == *:* ]]; then
    printf 'refusing to run with a colon in the temporary folder: %s\n' "$fixture_parent" >&2
    exit 1
fi
fixture=$(mktemp -d "$fixture_parent/pods-user-unit-start-test.XXXXXX")
marker=.pods-user-unit-start-test-fixture
touch "$fixture/$marker"
cleanup() {
    if [[ $fixture == /?* && $fixture == "$fixture_parent"/pods-user-unit-start-test.* && -f $fixture/$marker ]]; then
        rm -rf -- "$fixture"
    fi
}
trap cleanup EXIT
[[ $fixture == /?* && -f $fixture/$marker ]]

usage_exit=2
capabilities_exit=218
inactive_exit=3
uid=$(id -u)
user_unit="user@$uid.service"
runtime_dir=$fixture/runtime
probe_unit=pods-hardening-probe

fail() {
    printf 'user-unit-start test: %s\n' "$*" >&2
    if [[ -s $fixture/step.out ]]; then cat -- "$fixture/step.out" >&2; fi
    if [[ -s $fixture/step.err ]]; then cat -- "$fixture/step.err" >&2; fi
    if [[ -s $fixture/commands.log ]]; then cat -- "$fixture/commands.log" >&2; fi
    if [[ -s $fixture/args.log ]]; then cat -- "$fixture/args.log" >&2; fi
    exit 1
}

cd -- "$fixture"
mkdir -p -- stubs home runtime
: > step.out
: > step.err
: > commands.log
: > args.log

export TEST_COMMANDS=$fixture/commands.log
export TEST_ARGS=$fixture/args.log

cat > stubs/systemctl <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
printf 'systemctl%s\n' "$(printf ' %s' "$@")" >> "$TEST_COMMANDS"
case ${1:-} in
    --version)
        if ((${STUB_VERSION_STATUS:-0} != 0)); then
            exit "${STUB_VERSION_STATUS}"
        fi
        printf 'systemd 255 (255.4-1ubuntu8.18)\n+PAM +AUDIT +SELINUX +APPARMOR\n'
        ;;
    is-active)
        printf '%s\n' "${STUB_USER_STATE:-active}"
        exit "${STUB_USER_STATUS:-0}"
        ;;
    *)
        printf 'systemctl stub saw unexpected arguments: %s\n' "$*" >&2
        exit 99
        ;;
esac
STUB

cat > stubs/systemd-run <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
printf 'systemd-run\n' >> "$TEST_COMMANDS"
printf '%s\n' "$@" > "$TEST_ARGS"
if [[ -n ${STUB_RUN_STDERR:-} ]]; then
    printf '%s\n' "$STUB_RUN_STDERR" >&2
fi
exit "${STUB_RUN_STATUS:-0}"
STUB

chmod 0755 -- stubs/systemctl stubs/systemd-run

# Every real systemd tool must be shadowed inside the fixture before the helper runs once.
for stub_name in systemctl systemd-run; do
    resolved=$(PATH="$fixture/stubs:$PATH" command -v "$stub_name")
    [[ $resolved == "$fixture/stubs/$stub_name" ]] || fail "$stub_name resolved to $resolved, not $fixture/stubs/$stub_name"
done

[[ -x $helper ]] || fail "missing executable helper: $helper"
[[ -r $shipped_unit ]] || fail "missing shipped unit: $shipped_unit"

# Runs the helper with stubbed tools; sets $status and populates step.out, step.err, commands.log and args.log.
run_helper() {
    local github_actions=$1 version_status=$2 user_state=$3 user_status=$4 run_status=$5 run_stderr=$6
    shift 6
    : > step.out
    : > step.err
    : > commands.log
    : > args.log
    status=0
    local env_args=(
        -u BASH_ENV
        HOME="$fixture/home"
        XDG_RUNTIME_DIR="$runtime_dir"
        PATH="$fixture/stubs:$PATH"
        STUB_VERSION_STATUS="$version_status"
        STUB_USER_STATE="$user_state"
        STUB_USER_STATUS="$user_status"
        STUB_RUN_STATUS="$run_status"
        STUB_RUN_STDERR="$run_stderr"
    )
    if [[ $github_actions == __UNSET__ ]]; then
        env_args=(-u GITHUB_ACTIONS "${env_args[@]}")
    else
        env_args+=(GITHUB_ACTIONS="$github_actions")
    fi
    env "${env_args[@]}" bash "$helper" "$@" > step.out 2> step.err || status=$?
}

# Builds the expected systemd-run argv directly from a unit file's [Service] block starting at UMask=.
expected_args_for_unit() {
    local unit_path=$1
    local service_line umask_line install_line line
    # Sample lines: "7:[Service]", "14:UMask=0077", "41:[Install]".
    service_line=$(grep -n '^\[Service\]$' "$unit_path" | cut -d: -f1)
    umask_line=$(grep -n '^UMask=' "$unit_path" | cut -d: -f1)
    install_line=$(grep -n '^\[Install\]$' "$unit_path" | cut -d: -f1)
    ((service_line > 0 && umask_line > service_line && install_line > umask_line)) || fail "unexpected section layout in $unit_path"
    printf '%s\n' --user --wait --collect "--unit=$probe_unit"
    while IFS= read -r line; do
        if [[ -z $line || $line == '#'* || $line == ';'* ]]; then
            continue
        fi
        printf '%s\n%s\n' -p "${line//%t/$runtime_dir}"
    done < <(sed -n "${umask_line},$((install_line - 1))p" "$unit_path")
    printf '%s\n' /usr/bin/true
}

printf '%s\n' 'Testing refusal when GITHUB_ACTIONS is unset or false'
run_helper __UNSET__ 0 active 0 0 '' "$shipped_unit"
((status != 0)) || fail 'helper did not refuse when GITHUB_ACTIONS was unset'
grep -Fq 'user-unit-start:' step.err || fail 'missing script name in GITHUB_ACTIONS refusal'
grep -Fq 'GitHub Actions' step.err || fail 'missing GitHub Actions reason in refusal'
[[ ! -s commands.log ]] || fail 'helper ran commands despite unset GITHUB_ACTIONS'

run_helper false 0 active 0 0 '' "$shipped_unit"
((status != 0)) || fail 'helper did not refuse when GITHUB_ACTIONS=false'
[[ ! -s commands.log ]] || fail 'helper ran commands despite GITHUB_ACTIONS=false'

printf '%s\n' 'Testing wrong argument counts'
run_helper true 0 active 0 0 ''
((status == usage_exit)) || fail "expected exit $usage_exit with no arguments, got $status"
grep -Fq 'Usage:' step.err || fail 'missing Usage line with no arguments'
[[ ! -s commands.log ]] || fail 'helper ran commands despite missing arguments'

run_helper true 0 active 0 0 '' "$shipped_unit" extra
((status == usage_exit)) || fail "expected exit $usage_exit with two arguments, got $status"
[[ ! -s commands.log ]] || fail 'helper ran commands despite extra argument'

printf '%s\n' 'Testing a missing unit file'
missing_unit=$fixture/no-such.service
run_helper true 0 active 0 0 '' "$missing_unit"
((status != 0)) || fail 'helper succeeded on a missing unit file'
grep -Fq 'user-unit-start:' step.err || fail 'missing script name for missing unit file'
grep -Fq "$missing_unit" step.err || fail 'error did not name the missing unit file'
[[ ! -s commands.log ]] || fail 'helper ran commands despite missing unit file'

printf '%s\n' 'Testing a unit file with no UMask= line, UMask= outside [Service], or no hardening line'
cat > "$fixture/no-umask.service" <<'UNIT'
[Unit]
Description=no umask

[Service]
ExecStart=/usr/bin/true
NoNewPrivileges=yes

[Install]
WantedBy=graphical-session.target
UNIT
run_helper true 0 active 0 0 '' "$fixture/no-umask.service"
((status != 0)) || fail 'helper succeeded on a unit file with no UMask= line'
grep -Fq 'user-unit-start:' step.err || fail 'missing script name for unit without UMask='
grep -Fq "$fixture/no-umask.service" step.err || fail 'error did not name unit without UMask='
[[ ! -s commands.log ]] || fail 'helper ran commands for unit without UMask='

cat > "$fixture/umask-outside-service.service" <<'UNIT'
[Unit]
Description=umask in unit section
UMask=0077

[Service]
ExecStart=/usr/bin/true

[Install]
WantedBy=graphical-session.target
UNIT
run_helper true 0 active 0 0 '' "$fixture/umask-outside-service.service"
((status != 0)) || fail 'helper accepted UMask= outside [Service]'
[[ ! -s commands.log ]] || fail 'helper ran commands when UMask= was outside [Service]'

: > "$fixture/empty.service"
run_helper true 0 active 0 0 '' "$fixture/empty.service"
((status != 0)) || fail 'helper succeeded on an empty unit file'
[[ ! -s commands.log ]] || fail 'helper ran commands on an empty unit file'

printf '%s\n' 'Testing the real shipped unit file passes exact hardening properties and prints diagnostics'
run_helper true 0 active 0 0 '' "$shipped_unit"
((status == 0)) || fail "expected exit 0 on shipped unit, got $status"
[[ ! -s step.err ]] || fail 'unexpected stderr on shipped unit'
if [[ -r /proc/sys/kernel/apparmor_restrict_unprivileged_userns ]]; then
    expected_sysctl=$(< /proc/sys/kernel/apparmor_restrict_unprivileged_userns)
else
    expected_sysctl=absent
fi
expected_stdout=$(printf '%s\n' \
    "apparmor_restrict_unprivileged_userns=$expected_sysctl" \
    'systemd 255 (255.4-1ubuntu8.18)' \
    "$user_unit=active")
[[ $(< step.out) == "$expected_stdout" ]] || fail "unexpected diagnostics stdout: $(< step.out)"
! grep -Fq '+PAM' step.out || fail 'helper printed more than the first line of systemctl --version'
expected_args_for_unit "$shipped_unit" > expected-args.log
diff -u expected-args.log args.log || fail 'systemd-run arguments did not match the shipped unit file'
grep -Fxq "ReadWritePaths=$runtime_dir" args.log || fail '%t was not replaced by XDG_RUNTIME_DIR'
! grep -Fq '%t' args.log || fail 'unexpanded %t remained in systemd-run arguments'
! grep -Fq 'WantedBy=' args.log || fail 'directive after [Install] leaked into systemd-run arguments'
! grep -Fq 'ExecStart=' args.log || fail 'directive before UMask= leaked into systemd-run arguments'
! grep -Eq '^#' args.log || fail 'comment line leaked into systemd-run arguments'

printf '%s\n' 'Testing a failing systemd-run (exit 218/CAPABILITIES)'
capabilities_output=$'Finished with result: exit-code\nMain processes terminated with: code=exited/status=218/CAPABILITIES'
run_helper true 0 active 0 "$capabilities_exit" "$capabilities_output" "$shipped_unit"
((status == capabilities_exit)) || fail "expected exit $capabilities_exit from failing systemd-run, got $status"
grep -Fq 'status=218/CAPABILITIES' step.err || fail 'systemd-run output was swallowed'
grep -Fq "user-unit-start: $shipped_unit failed to start (exit $capabilities_exit)" step.err || fail 'missing failure summary naming script, unit file and exit status'

printf '%s\n' 'Testing an inactive user manager'
run_helper true 0 inactive "$inactive_exit" 0 '' "$shipped_unit"
((status != 0)) || fail 'helper succeeded when user manager was inactive'
grep -Fxq "$user_unit=inactive" step.out || fail 'helper did not print the inactive user manager state'
grep -Fq "user-unit-start: $user_unit is not active" step.err || fail 'missing inactive user manager error'
! grep -Fxq 'systemd-run' commands.log || fail 'systemd-run ran despite inactive user manager'

printf '%s\n' 'Testing a failing systemctl --version'
run_helper true 1 active 0 0 '' "$shipped_unit"
((status != 0)) || fail 'helper succeeded when systemctl --version failed'
grep -Fq 'user-unit-start: systemctl --version failed' step.err || fail 'missing systemctl --version failure message'
! grep -Fxq 'systemd-run' commands.log || fail 'systemd-run ran despite systemctl --version failure'

printf '%s\n' 'User unit start helper tests passed'
