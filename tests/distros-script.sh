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
strict_update='apt-get -o APT::Update::Error-Mode=any update'
check_command='setpriv --reuid=10001 --regid=10001 --clear-groups bash /workspace/tests/packaging.sh --check-distro'

fail() {
    printf 'distros-script test: %s\n' "$*" >&2
    cat step.log commands.log >&2
    exit 1
}

# Sample lines are "  packaging:", "        run: |", a docker run line that ends in "bash -euc '", the script, and "          '".
container_script() {
    local line previous='' in_job=false in_script=false found=false
    while IFS= read -r line || [[ -n $line ]]; do
        if [[ $line == *"$open_suffix" ]]; then
            # The workflow must have exactly one Docker script opener in the packaging run block.
            [[ $in_script == false && $found == false && $in_job == true && $previous == "$run_line" && $line == "$open_prefix"* ]] || return 1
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
        fi
        previous=$line
    done < "$workflow"
    [[ $found == true && $in_script == false ]]
}

# Runs the script from the fixture, so the relative stubs entry on PATH holds whatever TMPDIR is named; sets $status and $ran.
run_script() {
    local manager=$1 update_status=$2 install_status=$3
    : > commands.log
    status=0
    MANAGER=$manager STUB_UPDATE_STATUS=$update_status STUB_INSTALL_STATUS=$install_status \
        TEST_COMMANDS=$fixture/commands.log PATH="./stubs:$PATH" \
        bash -euc "$(< container.sh)" > step.log 2>&1 || status=$?
    mapfile -t ran < commands.log
}

cd -- "$fixture"
: > step.log
: > commands.log
container_script > container.sh || fail "could not read the container script from $workflow"
grep -Fq 'exec setpriv' container.sh || fail "could not read the container script from $workflow"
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
chmod 0755 -- stubs/apt-get stubs/setpriv

printf '%s\n' 'Testing an apt update that cannot fetch an index'
run_script apt "$apt_error" 0
[[ $status -eq $apt_error ]] || fail "the script ended with $status, not the update's $apt_error"
[[ ${#ran[@]} -eq 1 ]] || fail 'the script ran on after the failed update'
[[ ${ran[0]} == "$strict_update" ]] || fail "the update ran as '${ran[0]}', not '$strict_update'"

printf '%s\n' 'Testing an apt install that fails'
run_script apt 0 "$apt_error"
[[ $status -eq $apt_error ]] || fail "the script ended with $status, not the install's $apt_error"
[[ ${#ran[@]} -eq 2 && ${ran[1]} == 'apt-get install '* ]] || fail 'the script ran on after the failed install'

printf '%s\n' 'Testing an apt run with nothing wrong'
run_script apt 0 0
[[ $status -eq 0 ]] || fail "the script ended with $status"
[[ ${#ran[@]} -eq 3 ]] || fail "the script ran ${#ran[@]} commands, not update, install and the packaging check"
[[ ${ran[0]} == "$strict_update" && ${ran[1]} == 'apt-get install '* ]] || fail 'update and install did not run in that order'
[[ ${ran[2]} == "$check_command" ]] || fail "the packaging check ran as '${ran[2]}'"

printf '%s\n' 'Distro script tests passed'
