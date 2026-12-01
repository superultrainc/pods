#!/usr/bin/env bash
# Shared apt-get update check for workflow tests; callers define fail.

# Sample line is '      - run: sudo apt-get -o APT::Update::Error-Mode=any update && sudo apt-get install ...'.
check_strict_apt_updates() {
    local workflow_path=$1 expected_updates=$2
    local strict_update='apt-get -o APT::Update::Error-Mode=any update'
    local line line_no=0 update_count=0
    while IFS= read -r line || [[ -n $line ]]; do
        line_no=$((line_no + 1))
        [[ $line =~ ^[[:blank:]]*# ]] && continue
        if [[ $line == *apt-get*update* ]]; then
            update_count=$((update_count + 1))
            if [[ $line != *"$strict_update"* || $line == *'apt-get update'* ]]; then
                fail "line $line_no runs apt-get update without Error-Mode=any: $line"
            fi
        fi
    done < "$workflow_path"
    [[ $update_count -eq $expected_updates ]] || fail "expected $expected_updates apt-get update calls in $workflow_path, found $update_count"
}
