#!/usr/bin/env bash
# Exercises packaging/verify-release.sh with a throwaway key pair made inside its own fixture.
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
fixture_parent=$(realpath -e -- "${TMPDIR:-/tmp}")
fixture=$(mktemp -d "$fixture_parent/pods-verify-release.XXXXXX")
marker=.pods-verify-release-fixture
touch "$fixture/$marker"
cleanup() {
    if [[ $fixture == "$fixture_parent"/pods-verify-release.* && -f $fixture/$marker ]]; then
        rm -rf -- "$fixture"
    fi
}
trap cleanup EXIT
[[ $fixture == /?* && -f $fixture/$marker ]]
command -v minisign > /dev/null || { printf 'verify-release test: minisign is not installed\n' >&2; exit 1; }
cd -- "$fixture"
verify="$root/packaging/verify-release.sh"
version=1.2.3
digest_split=10

expect_error() {
    local pattern=$1
    shift
    if "$@" > result.log 2>&1; then
        printf 'Expected failure from %s\n' "$*" >&2
        return 1
    fi
    if ! grep -Fq -- "$pattern" result.log; then
        printf 'Expected "%s" from %s, got:\n' "$pattern" "$*" >&2
        cat result.log >&2
        return 1
    fi
}

remove_file() {
    local path=$1 resolved
    resolved=$(realpath -m -- "$path") || resolved=
    [[ $path == "$fixture"/?* && $resolved == "$fixture"/?* && -f $fixture/$marker ]] || {
        printf 'verify-release test: refusing to remove %s outside %s\n' "$path" "$fixture" >&2
        exit 1
    }
    rm -f -- "$path"
}

sign() {
    local key=$1 archive=$2
    minisign -S -s "$key" -m "$archive" < /dev/null > /dev/null
}

write_checksum() {
    local dir=$1 name=$2
    (cd -- "$dir" && sha256sum -- "$name" > "$name.sha256")
}

minisign -G -W -p good.pub -s good.key < /dev/null > /dev/null
minisign -G -W -p other.pub -s other.key < /dev/null > /dev/null
mkdir release
for arch in x86_64 aarch64; do
    name="pods-linux-$arch-$version.tar.zst"
    printf 'pods %s %s\n' "$arch" "$version" > "release/$name"
    write_checksum release "$name"
    sign good.key "release/$name"
done

fresh_copy() {
    local dir="$fixture/$1"
    cp -R -- release "$dir"
    printf '%s\n' "$dir"
}

printf '%s\n' 'Testing a good release'
"$verify" --key good.pub release "$version" > result.log
grep -Fxq "verified x86_64: release/pods-linux-x86_64-$version.tar.zst" result.log
grep -Fxq "verified aarch64: release/pods-linux-aarch64-$version.tar.zst" result.log
[[ $(grep -c . result.log) == 2 ]]

printf '%s\n' 'Testing a tampered archive with a matching checksum'
dir=$(fresh_copy tampered-archive)
name="pods-linux-aarch64-$version.tar.zst"
printf 'extra\n' >> "$dir/$name"
write_checksum "$dir" "$name"
expect_error "signature check failed for aarch64: $dir/$name" "$verify" --key good.pub "$dir" "$version"

printf '%s\n' 'Testing a tampered checksum'
dir=$(fresh_copy tampered-checksum)
name="pods-linux-x86_64-$version.tar.zst"
printf '%064d  %s\n' 0 "$name" > "$dir/$name.sha256"
expect_error "checksum mismatch for x86_64: $dir/$name.sha256" "$verify" --key good.pub "$dir" "$version"

printf '%s\n' 'Testing a checksum with a blank second line'
dir=$(fresh_copy padded-checksum)
name="pods-linux-aarch64-$version.tar.zst"
printf '\n' >> "$dir/$name.sha256"
expect_error "checksum mismatch for aarch64: $dir/$name.sha256" "$verify" --key good.pub "$dir" "$version"

printf '%s\n' 'Testing a checksum with a NUL byte inside the digest'
dir=$(fresh_copy nul-checksum)
name="pods-linux-x86_64-$version.tar.zst"
record=$(< "$dir/$name.sha256")
printf '%s\0%s\n' "${record:0:$digest_split}" "${record:$digest_split}" > "$dir/$name.sha256"
expect_error "checksum mismatch for x86_64: $dir/$name.sha256" "$verify" --key good.pub "$dir" "$version"

printf '%s\n' 'Testing a missing checksum'
dir=$(fresh_copy missing-checksum)
remove_file "$dir/pods-linux-aarch64-$version.tar.zst.sha256"
expect_error "missing checksum for aarch64: $dir/pods-linux-aarch64-$version.tar.zst.sha256" \
    "$verify" --key good.pub "$dir" "$version"

printf '%s\n' 'Testing a missing signature'
dir=$(fresh_copy missing-signature)
remove_file "$dir/pods-linux-x86_64-$version.tar.zst.minisig"
expect_error "missing signature for x86_64: $dir/pods-linux-x86_64-$version.tar.zst.minisig" \
    "$verify" --key good.pub "$dir" "$version"

printf '%s\n' 'Testing a signature made by another key'
dir=$(fresh_copy other-key)
name="pods-linux-aarch64-$version.tar.zst"
remove_file "$dir/$name.minisig"
sign other.key "$dir/$name"
expect_error "signature check failed for aarch64: $dir/$name" "$verify" --key good.pub "$dir" "$version"

printf '%s\n' 'Testing a missing archive for one architecture'
dir=$(fresh_copy missing-archive)
remove_file "$dir/pods-linux-aarch64-$version.tar.zst"
expect_error "missing archive for aarch64: $dir/pods-linux-aarch64-$version.tar.zst" \
    "$verify" --key good.pub "$dir" "$version"

printf '%s\n' 'Testing a missing public key'
expect_error "missing public key: $fixture/absent.pub" "$verify" --key "$fixture/absent.pub" release "$version"

printf '%s\n' 'Release verification tests passed'
