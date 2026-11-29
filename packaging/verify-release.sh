#!/usr/bin/env bash
# Checks the SHA-256 and the minisign signature of both release archives before they are published.
set -euo pipefail
export LC_ALL=C
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
# The tests pass --key to check against a throwaway key pair instead of the committed one.
key="$here/pods-release.pub"
architectures=(x86_64 aarch64)
usage='usage: verify-release.sh [--key FILE] DIR VERSION'

fail() {
    printf 'pods release check: %s\n' "$*" >&2
    exit 1
}

while (($#)); do
    case $1 in
        --key)
            [[ -n ${2:-} ]] || fail '--key requires a value'
            key=$2
            shift 2
            ;;
        -*) fail "$usage" ;;
        *) break ;;
    esac
done
(($# == 2)) || fail "$usage"
dir=$1
version=$2
[[ -n $version ]] || fail "$usage"
[[ -d $dir ]] || fail "missing release folder: $dir"
[[ -f $key ]] || fail "missing public key: $key"
command -v minisign > /dev/null || fail 'minisign is not installed'

check_architecture() {
    local arch=$1 name="pods-linux-$1-$version.tar.zst" archive actual
    archive="$dir/$name"
    [[ -f $archive ]] || fail "missing archive for $arch: $archive"
    [[ -f $archive.sha256 ]] || fail "missing checksum for $arch: $archive.sha256"
    [[ -f $archive.minisig ]] || fail "missing signature for $arch: $archive.minisig"
    # Sample input: 3a7bd3e2360a3d29eea436fcfb7e44c735d117c42d1c1835420b6b9942dd4f1b  pods-linux-x86_64-1.0.0.tar.zst
    [[ -r $archive.sha256 ]] || fail "could not read the $arch checksum: $archive.sha256"
    actual=$(cd -- "$dir" && sha256sum -- "$name") || fail "could not hash the $arch archive: $archive"
    printf '%s\n' "$actual" | cmp -s -- "$archive.sha256" - || fail "checksum mismatch for $arch: $archive.sha256"
    # minisign -V exits non-zero for a bad or foreign signature and for an unreadable file.
    minisign -Vqm "$archive" -x "$archive.minisig" -p "$key" ||
        fail "signature check failed for $arch: $archive"
    printf 'verified %s: %s\n' "$arch" "$archive"
}

for arch in "${architectures[@]}"; do
    check_architecture "$arch"
done
