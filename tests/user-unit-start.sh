#!/usr/bin/env bash
# Runs packaging/ci/user-unit-start.sh with stub systemctl, systemd-run and unshare inside its own fixture.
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
wrong_host_exit=1
runtime_dir=$fixture/runtime
probe_unit=pods-hardening-probe
userns_file=$fixture/apparmor_restrict_unprivileged_userns
absent_userns_file=$fixture/no-such-userns-file
control_line='user-unit-start: control unshare --user --map-root-user true exited'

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

cat > stubs/unshare <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
printf 'unshare%s\n' "$(printf ' %s' "$@")" >> "$TEST_COMMANDS"
if [[ "$*" != '--user --map-root-user true' ]]; then
    printf 'unshare stub saw unexpected arguments: %s\n' "$*" >&2
    exit 99
fi
exit "${STUB_UNSHARE_STATUS:-0}"
STUB

chmod 0755 -- stubs/systemctl stubs/systemd-run stubs/unshare

# Every real tool that touches systemd or user namespaces must be shadowed inside the fixture before the helper runs once.
for stub_name in systemctl systemd-run unshare; do
    resolved=$(PATH="$fixture/stubs:$PATH" command -v "$stub_name")
    [[ $resolved == "$fixture/stubs/$stub_name" ]] || fail "$stub_name resolved to $resolved, not $fixture/stubs/$stub_name"
done

[[ -x $helper ]] || fail "missing executable helper: $helper"
[[ -r $shipped_unit ]] || fail "missing shipped unit: $shipped_unit"

# Runs the helper with stubbed tools; sets $status and populates step.out, step.err, commands.log and args.log.
run_helper() {
    local github_actions=$1 version_status=$2 user_state=$3 user_status=$4 run_status=$5 run_stderr=$6
    local userns_value=$7 unshare_status=$8
    shift 8
    : > step.out
    : > step.err
    : > commands.log
    : > args.log
    local userns_path=$absent_userns_file
    if [[ $userns_value != __ABSENT__ ]]; then
        printf '%s\n' "$userns_value" > "$userns_file"
        userns_path=$userns_file
    fi
    status=0
    local env_args=(
        -u BASH_ENV
        HOME="$fixture/home"
        XDG_RUNTIME_DIR="$runtime_dir"
        PATH="$fixture/stubs:$PATH"
        USER_UNIT_START_USERNS_FILE="$userns_path"
        STUB_VERSION_STATUS="$version_status"
        STUB_USER_STATE="$user_state"
        STUB_USER_STATUS="$user_status"
        STUB_RUN_STATUS="$run_status"
        STUB_RUN_STDERR="$run_stderr"
        STUB_UNSHARE_STATUS="$unshare_status"
    )
    if [[ $github_actions == __UNSET__ ]]; then
        env_args=(-u GITHUB_ACTIONS "${env_args[@]}")
    else
        env_args+=(GITHUB_ACTIONS="$github_actions")
    fi
    env "${env_args[@]}" bash "$helper" "$@" > step.out 2> step.err || status=$?
}

# Fails unless every given line appears whole in the file, each after the one before it.
assert_lines_in_order() {
    local file=$1 previous=0 number expected_line
    shift
    for expected_line in "$@"; do
        # Sample grep -nFx output: "3:user-unit-start: control unshare --user --map-root-user true exited 1".
        number=$(grep -nFx -- "$expected_line" "$file" | head -n 1 | cut -d: -f1 || true)
        [[ -n $number ]] || fail "missing line in $file: $expected_line"
        ((number > previous)) || fail "line out of order in $file: $expected_line"
        previous=$number
    done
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
run_helper __UNSET__ 0 active 0 0 '' 1 1 "$shipped_unit" restricted
((status != 0)) || fail 'helper did not refuse when GITHUB_ACTIONS was unset'
grep -Fq 'user-unit-start:' step.err || fail 'missing script name in GITHUB_ACTIONS refusal'
grep -Fq 'GitHub Actions' step.err || fail 'missing GitHub Actions reason in refusal'
[[ ! -s commands.log ]] || fail 'helper ran commands despite unset GITHUB_ACTIONS'

run_helper false 0 active 0 0 '' 1 1 "$shipped_unit" restricted
((status != 0)) || fail 'helper did not refuse when GITHUB_ACTIONS=false'
[[ ! -s commands.log ]] || fail 'helper ran commands despite GITHUB_ACTIONS=false'

printf '%s\n' 'Testing wrong argument counts and a bad host state'
run_helper true 0 active 0 0 '' 1 1
((status == usage_exit)) || fail "expected exit $usage_exit with no arguments, got $status"
grep -Fq 'Usage:' step.err || fail 'missing Usage line with no arguments'
[[ ! -s commands.log ]] || fail 'helper ran commands despite missing arguments'

run_helper true 0 active 0 0 '' 1 1 "$shipped_unit"
((status == usage_exit)) || fail "expected exit $usage_exit with no host state, got $status"
[[ ! -s commands.log ]] || fail 'helper ran commands despite missing host state'

run_helper true 0 active 0 0 '' 1 1 "$shipped_unit" restricted extra
((status == usage_exit)) || fail "expected exit $usage_exit with three arguments, got $status"
[[ ! -s commands.log ]] || fail 'helper ran commands despite extra argument'

run_helper true 0 active 0 0 '' 1 1 "$shipped_unit" Restricted
((status == usage_exit)) || fail "expected exit $usage_exit with a bad host state, got $status"
grep -Fq 'restricted|unrestricted' step.err || fail 'Usage line did not name the two host states'
[[ ! -s commands.log ]] || fail 'helper ran commands despite a bad host state'

printf '%s\n' 'Testing a missing unit file'
missing_unit=$fixture/no-such.service
run_helper true 0 active 0 0 '' 1 1 "$missing_unit" restricted
((status != 0)) || fail 'helper succeeded on a missing unit file'
grep -Fxq "user-unit-start: cannot read unit file: $missing_unit" step.err || fail 'missing unit file error did not name the file'
[[ ! -s commands.log ]] || fail 'helper ran commands despite missing unit file'

printf '%s\n' 'Testing a directory and an unreadable file given as the unit file'
directory_unit=$fixture/directory.service
mkdir -- "$directory_unit"
run_helper true 0 active 0 0 '' 1 1 "$directory_unit" restricted
((status != 0)) || fail 'helper succeeded on a directory given as the unit file'
grep -Fxq "user-unit-start: cannot read unit file: $directory_unit" step.err || fail 'directory error did not name the directory'
[[ ! -s commands.log ]] || fail 'helper ran commands for a directory given as the unit file'

unreadable_unit=$fixture/unreadable.service
cp -- "$shipped_unit" "$unreadable_unit"
chmod 0000 -- "$unreadable_unit"
# Root reads a mode 0000 file, so this case runs only for a caller that cannot.
if [[ -r $unreadable_unit ]]; then
    printf '%s\n' 'Skipping the unreadable unit file case: this caller can read a mode 0000 file'
else
    run_helper true 0 active 0 0 '' 1 1 "$unreadable_unit" restricted
    ((status != 0)) || fail 'helper succeeded on an unreadable unit file'
    grep -Fxq "user-unit-start: cannot read unit file: $unreadable_unit" step.err || fail 'unreadable unit file error did not name the file'
    [[ ! -s commands.log ]] || fail 'helper ran commands for an unreadable unit file'
fi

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
run_helper true 0 active 0 0 '' 1 1 "$fixture/no-umask.service" restricted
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
run_helper true 0 active 0 0 '' 1 1 "$fixture/umask-outside-service.service" restricted
((status != 0)) || fail 'helper accepted UMask= outside [Service]'
[[ ! -s commands.log ]] || fail 'helper ran commands when UMask= was outside [Service]'

: > "$fixture/empty.service"
run_helper true 0 active 0 0 '' 1 1 "$fixture/empty.service" restricted
((status != 0)) || fail 'helper succeeded on an empty unit file'
[[ ! -s commands.log ]] || fail 'helper ran commands on an empty unit file'

printf '%s\n' 'Testing the real shipped unit file on a restricted host whose control is refused'
run_helper true 0 active 0 0 '' 1 1 "$shipped_unit" restricted
((status == 0)) || fail "expected exit 0 on shipped unit, got $status"
expected_stdout=$(printf '%s\n' \
    'host_state=restricted' \
    "$userns_file=1" \
    'systemd 255 (255.4-1ubuntu8.18)' \
    "$user_unit=active")
[[ $(< step.out) == "$expected_stdout" ]] || fail "unexpected diagnostics stdout: $(< step.out)"
expected_stderr=$(printf '%s\n' \
    "user-unit-start: $shipped_unit started (exit 0)" \
    "$control_line 1")
[[ $(< step.err) == "$expected_stderr" ]] || fail "unexpected stderr on shipped unit: $(< step.err)"
assert_lines_in_order commands.log 'systemd-run' 'unshare --user --map-root-user true'
! grep -Fq '+PAM' step.out || fail 'helper printed more than the first line of systemctl --version'
expected_args_for_unit "$shipped_unit" > expected-args.log
diff -u expected-args.log args.log || fail 'systemd-run arguments did not match the shipped unit file'
grep -Fxq "ReadWritePaths=$runtime_dir" args.log || fail '%t was not replaced by XDG_RUNTIME_DIR'
! grep -Fq '%t' args.log || fail 'unexpanded %t remained in systemd-run arguments'
! grep -Fq 'WantedBy=' args.log || fail 'directive after [Install] leaked into systemd-run arguments'
! grep -Fq 'ExecStart=' args.log || fail 'directive before UMask= leaked into systemd-run arguments'
! grep -Eq '^#' args.log || fail 'comment line leaked into systemd-run arguments'

printf '%s\n' 'Testing the unrestricted host whose control is allowed'
run_helper true 0 active 0 0 '' 0 0 "$shipped_unit" unrestricted
((status == 0)) || fail "expected exit 0 on an unrestricted host, got $status"
grep -Fxq 'host_state=unrestricted' step.out || fail 'missing host state line for unrestricted'
grep -Fxq "$userns_file=0" step.out || fail 'missing readback line for unrestricted'
expected_stderr=$(printf '%s\n' \
    "user-unit-start: $shipped_unit started (exit 0)" \
    "$control_line 0")
[[ $(< step.err) == "$expected_stderr" ]] || fail "unexpected stderr on unrestricted host: $(< step.err)"

printf '%s\n' 'Testing a readback that disagrees with the stated host state'
# Sample case line: "restricted 0 1 1" is the stated state, the value read back, the value that state needs and an agreeing control status.
for case_line in 'restricted 0 1 1' 'unrestricted 1 0 0' 'restricted __ABSENT__ 1 1' 'unrestricted __ABSENT__ 0 0'; do
    read -r stated value needed control_status <<< "$case_line"
    run_helper true 0 active 0 0 '' "$value" "$control_status" "$shipped_unit" "$stated"
    shown=$value
    read_path=$userns_file
    if [[ $value == __ABSENT__ ]]; then
        shown=absent
        read_path=$absent_userns_file
    fi
    ((status == wrong_host_exit)) || fail "expected exit $wrong_host_exit for $stated with readback $shown, got $status"
    grep -Fxq "$read_path=$shown" step.out || fail "missing readback line $shown for $stated"
    grep -Fxq "user-unit-start: host state $stated needs $read_path=$needed, read $shown" step.err || fail "missing readback mismatch line for $stated with $shown"
    [[ ! -s commands.log ]] || fail "helper ran commands for $stated with readback $shown"
done

printf '%s\n' 'Testing a control that disagrees with the stated host state'
run_helper true 0 active 0 0 '' 1 0 "$shipped_unit" restricted
((status == wrong_host_exit)) || fail "expected exit $wrong_host_exit when the control was allowed on a restricted host, got $status"
assert_lines_in_order step.err \
    "user-unit-start: $shipped_unit started (exit 0)" \
    "$control_line 0" \
    'user-unit-start: host is not restricted: the control was given capabilities in a new user namespace, so the start proved nothing'

run_helper true 0 active 0 0 '' 0 1 "$shipped_unit" unrestricted
((status == wrong_host_exit)) || fail "expected exit $wrong_host_exit when the control was refused on an unrestricted host, got $status"
assert_lines_in_order step.err \
    "user-unit-start: $shipped_unit started (exit 0)" \
    "$control_line 1" \
    'user-unit-start: host is not unrestricted: the control was refused in a new user namespace, so the start proved nothing'

printf '%s\n' 'Testing a failing systemd-run (exit 218/CAPABILITIES) with an agreeing control'
capabilities_output=$'Finished with result: exit-code\nMain processes terminated with: code=exited/status=218/CAPABILITIES'
run_helper true 0 active 0 "$capabilities_exit" "$capabilities_output" 1 1 "$shipped_unit" restricted
((status == capabilities_exit)) || fail "expected exit $capabilities_exit from failing systemd-run, got $status"
grep -Fq 'status=218/CAPABILITIES' step.err || fail 'systemd-run output was swallowed'
assert_lines_in_order step.err \
    "user-unit-start: $shipped_unit failed to start (exit $capabilities_exit)" \
    "$control_line 1"
! grep -Fq 'user-unit-start: host is not' step.err || fail 'agreeing control was reported as a wrong host'

printf '%s\n' 'Testing a failing systemd-run with a disagreeing control'
run_helper true 0 active 0 "$capabilities_exit" "$capabilities_output" 1 0 "$shipped_unit" restricted
((status == wrong_host_exit)) || fail "expected exit $wrong_host_exit for a failed start on a host that is not restricted, got $status"
assert_lines_in_order step.err \
    "user-unit-start: $shipped_unit failed to start (exit $capabilities_exit)" \
    "$control_line 0" \
    'user-unit-start: host is not restricted: the control was given capabilities in a new user namespace, so the start proved nothing'

printf '%s\n' 'Testing an inactive user manager'
run_helper true 0 inactive "$inactive_exit" 0 '' 1 1 "$shipped_unit" restricted
((status != 0)) || fail 'helper succeeded when user manager was inactive'
grep -Fxq "$user_unit=inactive" step.out || fail 'helper did not print the inactive user manager state'
grep -Fq "user-unit-start: $user_unit is not active" step.err || fail 'missing inactive user manager error'
! grep -Fxq 'systemd-run' commands.log || fail 'systemd-run ran despite inactive user manager'

printf '%s\n' 'Testing a reloading user manager, for which is-active exits 0'
run_helper true 0 reloading 0 0 '' 1 1 "$shipped_unit" restricted
((status != 0)) || fail 'helper succeeded when user manager was reloading'
grep -Fxq "$user_unit=reloading" step.out || fail 'helper did not print the reloading user manager state'
grep -Fxq "user-unit-start: $user_unit is not active (reloading, exit 0)" step.err || fail 'missing reloading user manager error'
! grep -Fxq 'systemd-run' commands.log || fail 'systemd-run ran despite reloading user manager'

printf '%s\n' 'Testing a failing systemctl --version'
run_helper true 1 active 0 0 '' 1 1 "$shipped_unit" restricted
((status != 0)) || fail 'helper succeeded when systemctl --version failed'
grep -Fq 'user-unit-start: systemctl --version failed' step.err || fail 'missing systemctl --version failure message'
! grep -Fxq 'systemd-run' commands.log || fail 'systemd-run ran despite systemctl --version failure'

printf '%s\n' 'Testing that a semicolon comment inside the hardening block is not passed on'
cat > "$fixture/semicolon.service" <<'UNIT'
[Service]
ExecStart=/usr/bin/true
UMask=0077
; ProtectSystem=strict
NoNewPrivileges=yes

[Install]
WantedBy=default.target
UNIT
run_helper true 0 active 0 0 '' 1 1 "$fixture/semicolon.service" restricted
((status == 0)) || fail "expected exit 0 on a unit with a semicolon comment, got $status"
printf '%s\n' --user --wait --collect "--unit=$probe_unit" -p UMask=0077 -p NoNewPrivileges=yes /usr/bin/true > expected-args.log
diff -u expected-args.log args.log || fail 'semicolon comment line leaked into systemd-run arguments'

printf '%s\n' 'Testing that a last hardening line with no final newline is passed on'
printf '%s\n' '[Service]' 'ExecStart=/usr/bin/true' 'UMask=0077' > "$fixture/no-final-newline.service"
printf '%s' 'NoNewPrivileges=yes' >> "$fixture/no-final-newline.service"
run_helper true 0 active 0 0 '' 1 1 "$fixture/no-final-newline.service" restricted
((status == 0)) || fail "expected exit 0 on a unit with no final newline, got $status"
printf '%s\n' --user --wait --collect "--unit=$probe_unit" -p UMask=0077 -p NoNewPrivileges=yes /usr/bin/true > expected-args.log
diff -u expected-args.log args.log || fail 'last line with no final newline was not passed to systemd-run'

printf '%s\n' 'User unit start helper tests passed'
