#!/usr/bin/env bash
# Runs the container script of distros.yml, as the job does, with stub package commands of its own.
set -euo pipefail
shopt -s inherit_errexit
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
workflow=$root/.github/workflows/distros.yml
fixture_parent=$(realpath -e -- "${TMPDIR:-/tmp}")
fixture=$(mktemp -d "$fixture_parent/pods-distros-script.XXXXXX")
marker=.pods-distros-script-fixture
touch "$fixture/$marker"
cleanup() {
    if [[ $fixture == "$fixture_parent"/pods-distros-script.* && -f $fixture/$marker ]]; then
        rm -rf -- "$fixture"
    fi
}
trap cleanup EXIT
[[ $fixture == /?* && -f $fixture/$marker ]]
job_line='  packaging:'
job_indent='  '
run_line='        run: |'
script_indent='          '
open_prefix="${script_indent}docker run "
open_suffix=" bash -euc '"
close_line="          '"
# apt-get exits 100 on any error of its own.
apt_error=100
pull_error=125
strict_update='apt-get -o APT::Update::Error-Mode=any -o Acquire::Retries=3 -o Acquire::http::Timeout=15 -o Acquire::By-Hash=no update'
install_prefix='apt-get -o Acquire::Retries=3 -o Acquire::http::Timeout=15 install '
check_command='setpriv --reuid=10001 --regid=10001 --clear-groups bash /workspace/tests/packaging.sh --check-distro'

fail() {
    printf 'distros-script test: %s\n' "$*" >&2
    cat step.log commands.log >&2
    exit 1
}

# Sample lines are "  packaging:", "        run: |", and indented lines of the step body.
step_script() {
    local line in_job=false in_run=false found=false
    while IFS= read -r line || [[ -n $line ]]; do
        if [[ $in_run == true ]]; then
            if [[ $line == "$script_indent"* ]]; then
                printf '%s\n' "${line#"$script_indent"}"
            elif [[ $line =~ ^[[:blank:]]*$ ]]; then
                printf '\n'
            else
                in_run=false
            fi
        elif [[ $line == "$job_line" ]]; then
            in_job=true
        elif [[ $in_job == true && $line == "$job_indent"[![:space:]]* ]]; then
            in_job=false
        elif [[ $in_job == true && $line == "$run_line" ]]; then
            [[ $found == false ]] || return 1
            in_run=true
            found=true
        fi
    done < "$workflow"
    [[ $found == true ]]
}

# Sample lines are "  packaging:", "        run: |", a docker run line ending in "bash -euc '", the script, and "          '".
container_script() {
    local line in_job=false in_run=false in_script=false found=false
    while IFS= read -r line || [[ -n $line ]]; do
        if [[ $line == *"$open_suffix" ]]; then
            # The workflow must have exactly one Docker script opener in the packaging run block.
            [[ $in_script == false && $found == false && $in_job == true && $in_run == true && $line == "$open_prefix"* ]] || return 1
            in_script=true
        elif [[ $in_script == true ]]; then
            if [[ $line == "$close_line" ]]; then
                in_script=false
                found=true
            elif [[ $line == "$script_indent"* || $line =~ ^[[:blank:]]*$ ]]; then
                printf '%s\n' "$line"
            else
                return 1
            fi
        elif [[ $line == "$job_line" ]]; then
            in_job=true
        elif [[ $in_job == true && $line == "$job_indent"[![:space:]]* ]]; then
            in_job=false
            in_run=false
        elif [[ $in_job == true && $line == "$run_line" ]]; then
            in_run=true
        elif [[ $in_run == true && $line != "$script_indent"* && ! $line =~ ^[[:blank:]]*$ ]]; then
            in_run=false
        fi
    done < "$workflow"
    [[ $found == true && $in_script == false ]]
}

# Runs the container script from the fixture, so the relative stubs entry on PATH holds whatever TMPDIR is named; sets $status and $ran.
run_script() {
    local manager=$1 update_status=$2 install_status=$3
    : > commands.log
    status=0
    MANAGER=$manager STUB_UPDATE_STATUS=$update_status STUB_INSTALL_STATUS=$install_status \
        TEST_COMMANDS=$fixture/commands.log PATH="./stubs:$PATH" \
        bash -euc "$(< container.sh)" > step.log 2>&1 || status=$?
    mapfile -t ran < commands.log
}

# Runs the outer packaging step with stub docker and sleep; sets $status and $ran.
run_step() {
    local fail_count=$1
    : > commands.log
    : > pull-count
    status=0
    IMAGE=example.invalid/pods:test MANAGER=apt STUB_PULL_FAILS=$fail_count STUB_PULL_ERROR=$pull_error \
        TEST_COMMANDS=$fixture/commands.log TEST_PULL_COUNT=$fixture/pull-count PATH="./stubs:$PATH" \
        bash -eu step.sh > step.log 2>&1 || status=$?
    mapfile -t ran < commands.log
}

cd -- "$fixture"
: > step.log
: > commands.log
step_script > step.sh || fail "could not read the packaging step from $workflow"
container_script > container.sh || fail "could not read the container script from $workflow"
grep -Fq 'exec setpriv' container.sh || fail "could not read the container script from $workflow"
grep -Fq 'mirror+file:/etc/apt/mirrors.txt' container.sh || fail "container script does not configure apt mirror+file"
mkdir -- stubs
cat > stubs/apt-get <<'STUB'
#!/usr/bin/env bash
printf 'apt-get%s\n' "$(printf ' %q' "$@")" >> "$TEST_COMMANDS"
for argument in "$@"; do
    case $argument in
        update) exit "$STUB_UPDATE_STATUS" ;;
        install) exit "$STUB_INSTALL_STATUS" ;;
    esac
done
STUB
cat > stubs/setpriv <<'STUB'
#!/usr/bin/env bash
printf 'setpriv%s\n' "$(printf ' %q' "$@")" >> "$TEST_COMMANDS"
STUB
cat > stubs/docker <<'STUB'
#!/usr/bin/env bash
if [[ ${1:-} == pull ]]; then
    count=$(< "$TEST_PULL_COUNT")
    count=$(( ${count:-0} + 1 ))
    printf '%s\n' "$count" > "$TEST_PULL_COUNT"
    printf 'docker pull %s\n' "${2:-}" >> "$TEST_COMMANDS"
    if (( count <= STUB_PULL_FAILS )); then
        printf 'docker: toomanyrequests: Rate exceeded\n' >&2
        exit "$STUB_PULL_ERROR"
    fi
    exit 0
fi
printf 'docker %s\n' "${1:-}" >> "$TEST_COMMANDS"
STUB
cat > stubs/sleep <<'STUB'
#!/usr/bin/env bash
printf 'sleep %s\n' "$*" >> "$TEST_COMMANDS"
STUB
chmod 0755 -- stubs/apt-get stubs/setpriv stubs/docker stubs/sleep

printf '%s\n' 'Testing an apt update that cannot fetch an index'
run_script apt "$apt_error" 0
[[ $status -eq $apt_error ]] || fail "the script ended with $status, not the update's $apt_error"
[[ ${#ran[@]} -eq 1 ]] || fail 'the script ran on after the failed update'
[[ ${ran[0]} == "$strict_update" ]] || fail "the update ran as '${ran[0]}', not '$strict_update'"

printf '%s\n' 'Testing an apt install that fails'
run_script apt 0 "$apt_error"
[[ $status -eq $apt_error ]] || fail "the script ended with $status, not the install's $apt_error"
[[ ${#ran[@]} -eq 2 && ${ran[1]} == "$install_prefix"* ]] || fail "the install ran as '${ran[1]:-}', not '${install_prefix}*'"

printf '%s\n' 'Testing an apt run with nothing wrong'
run_script apt 0 0
[[ $status -eq 0 ]] || fail "the script ended with $status"
[[ ${#ran[@]} -eq 3 ]] || fail "the script ran ${#ran[@]} commands, not update, install and the packaging check"
[[ ${ran[0]} == "$strict_update" && ${ran[1]} == "$install_prefix"* ]] || fail 'update and install did not run in that order'
[[ ${ran[2]} == "$check_command" ]] || fail "the packaging check ran as '${ran[2]}'"

printf '%s\n' 'Testing an image pull that fails all three tries'
run_step 3
[[ $status -eq $pull_error ]] || fail "the step ended with $status, not the pull's $pull_error"
[[ ${#ran[@]} -eq 5 ]] || fail "expected 3 pulls and 2 sleeps, got ${#ran[@]} commands"
[[ ${ran[0]} == 'docker pull example.invalid/pods:test' && ${ran[1]} == 'sleep 5' && ${ran[2]} == 'docker pull example.invalid/pods:test' && ${ran[3]} == 'sleep 10' && ${ran[4]} == 'docker pull example.invalid/pods:test' ]] || fail 'the pull retry sequence did not match'
grep -Fq 'Rate exceeded' step.log || fail 'the registry error was not preserved'

printf '%s\n' 'Testing an image pull that recovers on the third try'
run_step 2
[[ $status -eq 0 ]] || fail "the step ended with $status after a recovered pull"
[[ ${#ran[@]} -eq 6 && ${ran[5]} == 'docker run' ]] || fail 'the step did not run the container after recovering'

printf '%s\n' 'Testing an image pull that succeeds on the first try'
run_step 0
[[ $status -eq 0 ]] || fail "the step ended with $status"
[[ ${#ran[@]} -eq 2 && ${ran[0]} == 'docker pull example.invalid/pods:test' && ${ran[1]} == 'docker run' ]] || fail 'an immediate pull did not proceed straight to docker run'

printf '%s\n' 'Distro script tests passed'
