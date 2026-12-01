#!/usr/bin/env bash
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
fixture_parent=$(realpath -e -- "${TMPDIR:-/tmp}")
# A colon splits every PATH entry built from the fixture, so the machine's own commands would run in place of the stubs.
if [[ $fixture_parent == *:* ]]; then
    printf 'refusing to run with a colon in the temporary folder: %s\n' "$fixture_parent" >&2
    exit 1
fi
fixture=$(mktemp -d "$fixture_parent/pods-packaging.XXXXXX")
touch "$fixture/.pods-packaging-fixture"
server=
cleanup() {
    local result=$?
    if [[ -n $server ]]; then
        kill "$server" 2>/dev/null || true
        wait "$server" 2>/dev/null || true
    fi
    if [[ $fixture == "$fixture_parent"/pods-packaging.* && -f $fixture/.pods-packaging-fixture ]]; then
        if ((result != 0)); then
            for log in "$fixture"/{result,commands,server}.log; do
                if [[ -f $log ]]; then cat -- "$log" >&2; fi
            done
        fi
        rm -rf -- "$fixture"
    fi
}
trap cleanup EXIT
[[ $fixture == /?* && -f $fixture/.pods-packaging-fixture ]]
printf 'Packaging fixture: %s\n' "$fixture"
cd -- "$fixture"
export HOME="$fixture/home"
export XDG_CONFIG_HOME="$HOME/config" XDG_DATA_HOME="$HOME/data" XDG_STATE_HOME="$HOME/state"
export XDG_CACHE_HOME="$HOME/cache" XDG_RUNTIME_DIR="$fixture/runtime" TMPDIR="$fixture/tmp"
export TEST_COMMANDS="$fixture/commands.log"
if [[ ${1:-} == --check-distro ]]; then
    PODS_SKIP_PACKAGES=0 "$root/packaging/dependencies.sh" check
fi
export PODS_SKIP_PACKAGES=1
export XDG_CURRENT_DESKTOP=GNOME
unset PODS_SKIP_SERVICE INVOCATION_ID
mkdir -p -- "$HOME" "$XDG_RUNTIME_DIR" "$TMPDIR" "$XDG_CACHE_HOME" stubs
export PATH="$fixture/stubs:$PATH"
app="$XDG_DATA_HOME/pods/app"
install="$root/packaging/install.sh"
uninstall="$root/packaging/uninstall.sh"
plugin="$HOME/.config/omarchy/plugins"
unit="$XDG_CONFIG_HOME/systemd/user/podsd.service"
gnome_uuid=pods@superwhisper.com
gnome_link="$XDG_DATA_HOME/gnome-shell/extensions/$gnome_uuid"
plasma_id=com.superwhisper.pods
plasma_link="$XDG_DATA_HOME/plasma/plasmoids/$plasma_id"
plasma_source="$root/packaging/plasma-widget/$plasma_id"
status_icons="$XDG_DATA_HOME/icons/hicolor/scalable/status"
shadow="$XDG_DATA_HOME/systemd/user/podsd.service"
default_shadow="$HOME/.local/share/systemd/user/podsd.service"
marker='# >>> Pods: pods on PATH >>>'

expect_error() {
    local pattern=$1
    shift
    if "$@" > result.log 2>&1; then
        printf 'Expected failure from %s\n' "$*" >&2
        return 1
    fi
    grep -Fq -- "$pattern" result.log
}

# Deletes one file this suite made, only from below the marked fixture.
remove_fixture_file() {
    if [[ $1 != /?* || $1 != "$fixture/"* || ! -f $fixture/.pods-packaging-fixture ]]; then
        printf 'refusing to delete outside the fixture: %s\n' "$1" >&2
        return 1
    fi
    rm -- "$1"
}

# Deletes one tree this suite made, only when it also resolves below the marked fixture.
remove_fixture_tree() {
    local resolved
    resolved=$(realpath -m -- "$1") || resolved=
    if [[ $1 != "$fixture"/?* || $resolved != "$fixture"/?* || ! -f $fixture/.pods-packaging-fixture ]]; then
        printf 'refusing to delete outside the fixture: %s\n' "$1" >&2
        return 1
    fi
    rm -r -- "$1"
}

cat > stubs/systemctl <<'STUB'
#!/bin/sh
set -eu
printf '%s\n' "systemctl $*" >> "$TEST_COMMANDS"
[ "$1" = --user ] || exit 3
case "$2" in
    is-active|is-enabled) test -f "$XDG_RUNTIME_DIR/$4.${2#is-}" ;;
    enable) touch "$XDG_RUNTIME_DIR/$3.enabled" ;;
    start|restart)
        readlink "$XDG_DATA_HOME/pods/app/current" >> "$TEST_COMMANDS" || true
        touch "$XDG_RUNTIME_DIR/$3.active"
        ;;
    stop) rm -f -- "$XDG_RUNTIME_DIR/$3.active" ;;
    disable)
        case "$3" in
            --now) rm -f -- "$XDG_RUNTIME_DIR/$4.active" "$XDG_RUNTIME_DIR/$4.enabled" ;;
            *) rm -f -- "$XDG_RUNTIME_DIR/$3.enabled" ;;
        esac
        ;;
    daemon-reload) ;;
    show)
        # Answers show -p FragmentPath --value UNIT with the first unit file on the user search path.
        [ "$3 $4 $5" = '-p FragmentPath --value' ] || exit 4
        for fragment in "$XDG_CONFIG_HOME/systemd/user/$6" "$XDG_RUNTIME_DIR/systemd/user/$6" \
            "$XDG_DATA_HOME/systemd/user/$6" "$HOME/.local/share/systemd/user/$6"; do
            if [ -e "$fragment" ] || [ -L "$fragment" ]; then
                printf '%s\n' "$fragment"
                exit 0
            fi
        done
        printf '\n'
        ;;
    *) exit 4 ;;
esac
STUB
cat > stubs/busctl <<'STUB'
#!/bin/sh
printf 'as 0\n'
STUB
cat > stubs/omarchy <<'STUB'
#!/bin/sh
printf '%s\n' "omarchy $*" >> "$TEST_COMMANDS"
STUB
cat > stubs/omarchy-shell <<'STUB'
#!/bin/sh
printf '%s\n' "omarchy-shell $*" >> "$TEST_COMMANDS"
STUB
cat > stubs/gnome-extensions <<'STUB'
#!/bin/sh
printf '%s\n' "gnome-extensions $*" >> "$TEST_COMMANDS"
test "${PODS_TEST_GNOME_ENABLE_FAIL:-0}" != 1
STUB
cat > stubs/plasmashell <<'STUB'
#!/bin/sh
exit 0
STUB
cat > stubs/gtk-update-icon-cache <<'STUB'
#!/bin/sh
printf '%s\n' "gtk-update-icon-cache $*" >> "$TEST_COMMANDS"
STUB
# The machine's own pacman must never answer the installers' package checks.
cat > stubs/pacman <<'STUB'
#!/bin/sh
exit 1
STUB
chmod 0755 -- stubs/*

write_binary() {
    local path=$1 version=$2 status=$3
    printf '#!/bin/sh\nversion="%s"\nstatus=\x27%s\x27\n' "$version" "$status" > "$path"
    cat >> "$path" <<'STUB'
case "$1" in
    --version) printf 'pods %s\n' "$version" ;;
    state-dir) printf '%s\n' "${PODS_TEST_STATE_DIR:-$XDG_STATE_HOME/pods}" ;;
    status) printf '%s\n' "$status" ;;
    *) exit 6 ;;
esac
STUB
    chmod 0755 -- "$path"
}

version=1.0.0
upgrade=1.1.0
status='{"connected":false,"schema_version":1}'
arch=$(uname -m)
name="pods-linux-$arch-$version"
archive="$name.tar.zst"
write_binary "$fixture/pods-good" "$version" "$status"
write_binary "$fixture/pods-bad" "$upgrade" 'schema_version but no JSON'
write_binary "$fixture/pods-upgrade" "$upgrade" "$status"

printf '%s\n' 'Testing that the suite refuses to delete outside its fixture'
# Every target sits inside the real fixture, so a guard that failed open could only delete there.
probe="$fixture/delete-guard"
mkdir -- "$probe"
touch -- "$probe/.pods-packaging-fixture"
# The guard must accept this, so each refusal against $probe comes from a path check, not the marker.
mkdir -- "$probe/accepted"
fixture=$probe remove_fixture_tree "$probe/accepted"
absent=pods-packaging-absent
ln -s -- "$fixture" "$probe/escape"
fixture=$probe expect_error 'refusing to delete outside the fixture' remove_fixture_tree ''
fixture=$probe expect_error 'refusing to delete outside the fixture' remove_fixture_tree "delete-guard/$absent"
fixture=$probe expect_error 'refusing to delete outside the fixture' remove_fixture_tree "$probe/../$absent"
fixture=$probe expect_error 'refusing to delete outside the fixture' remove_fixture_tree "$probe/escape/$absent"
remove_fixture_file "$probe/escape"
unmarked="$probe/$absent"
mkdir -- "$unmarked"
# The helper sees fixture=$unmarked, a folder with no marker file.
fixture=$unmarked expect_error 'refusing to delete outside the fixture' remove_fixture_tree "$unmarked/inner"

printf '%s\n' 'Testing that the suite refuses a temporary folder with a colon'
# Clearing the inherited environment blocks startup hooks, and the restricted PATH stops a missing refusal at mktemp.
mkdir -- 'co:lon' guard-path
ln -s -- "$(command -v dirname)" "$(command -v realpath)" guard-path/
expect_error 'refusing to run with a colon in the temporary folder' /usr/bin/env -i TMPDIR="$fixture/co:lon" PATH="$fixture/guard-path" "$BASH" "$root/tests/packaging.sh"
printf 'refusing to run with a colon in the temporary folder: %s\n' "$fixture/co:lon" | cmp -- - result.log

printf '%s\n' 'Testing archive reproducibility and bundle checksums'
pack="$root/packaging/package.sh"
"$pack" --binary "$fixture/pods-good" --output "$fixture/fixture-dist" > /dev/null
"$pack" --binary "$fixture/pods-good" --output "$fixture/repeat-dist" > /dev/null
cmp -- "fixture-dist/$archive" "repeat-dist/$archive"
(cd -- fixture-dist && sha256sum -c --strict "$archive.sha256")
mkdir extracted
tar --zstd -xf "fixture-dist/$archive" -C extracted
(cd -- "extracted/$name" && sha256sum -c --strict MANIFEST.sha256 && [[ -x bin/pods ]])
bundle="extracted/$name"
cmp -- "$root/README.md" "$bundle/README.md"
# The plugin folder carries its own README beside Panel.qml, as the stock Omarchy plugins do.
cmp -- "$root/packaging/plugin/README.md" "$bundle/plugin/README.md"
grep -Fqx -- "$(cd -- "$bundle" && sha256sum -- plugin/README.md)" "$bundle/MANIFEST.sha256"
cmp -- "$root/LICENSE" "$bundle/licenses/LICENSE"
cmp -- "$root/packaging/third-party-licenses.txt" "$bundle/licenses/third-party-licenses.txt"
for file in README.md licenses/LICENSE licenses/third-party-licenses.txt; do
    grep -Fqx -- "$(cd -- "$bundle" && sha256sum -- "$file")" "$bundle/MANIFEST.sha256"
done
[[ $(cd -- "$bundle/licenses" && find . -mindepth 1 | sort) == $'./LICENSE\n./third-party-licenses.txt' ]]
for file in podsd.service pods-setup.service setup-user; do
    cmp -- "$root/packaging/package/$file" "$bundle/package/$file"
    grep -Fqx -- "$(cd -- "$bundle" && sha256sum -- "package/$file")" "$bundle/MANIFEST.sha256"
done
[[ $(cd -- "$bundle/package" && find . -mindepth 1 | LC_ALL=C sort) == $'./pods-setup.service\n./podsd.service\n./setup-user' ]]
[[ -x $bundle/package/setup-user && ! -x $bundle/package/podsd.service && ! -x $bundle/package/pods-setup.service ]]
# The packaged unit is the web installer's unit with only its program path changed.
diff -- <(grep -v '^ExecStart=' "$root/packaging/systemd/podsd.service") <(grep -v '^ExecStart=' "$bundle/package/podsd.service")
grep -Fqx 'ExecStart=%h/.local/bin/pods daemon' "$root/packaging/systemd/podsd.service"
grep -Fqx 'ExecStart=/usr/bin/pods daemon' "$bundle/package/podsd.service"
[[ $(grep -c '^ExecStart=' "$bundle/package/podsd.service") == 1 ]]
tar --zstd --numeric-owner -tvf "fixture-dist/$archive" > listing.log
new_entries=8
owned=0
# Sample input: -rw-r--r-- 0/0 1078 1970-01-01 00:00 pods-linux-x86_64-1.0.0/licenses/LICENSE
while read -r _ owner _ _ _ path; do
    case $path in
        "$name"/README.md|"$name"/licenses/|"$name"/licenses/LICENSE|"$name"/licenses/third-party-licenses.txt|\
        "$name"/package/|"$name"/package/podsd.service|"$name"/package/pods-setup.service|"$name"/package/setup-user)
            [[ $owner == 0/0 ]]
            owned=$((owned + 1))
            ;;
    esac
done < listing.log
((owned == new_entries))
bundled_plasma="extracted/$name/plasma-widget/$plasma_id"
for file in metadata.json contents/config/main.xml contents/config/config.qml \
    contents/ui/main.qml contents/ui/PodsModel.js contents/ui/CompactRepresentation.qml \
    contents/ui/FullRepresentation.qml; do
    cmp -- "$plasma_source/$file" "$bundled_plasma/$file"
    grep -Fq -- "  plasma-widget/$plasma_id/$file" "extracted/$name/MANIFEST.sha256"
done
cmp -- "$root/Model.js" "$bundled_plasma/contents/ui/Model.js"
grep -Fq -- "  plasma-widget/$plasma_id/contents/ui/Model.js" "extracted/$name/MANIFEST.sha256"
expected_plasma=$({ cd -- "$plasma_source" && find . -type f; printf './contents/ui/Model.js\n'; } | sort)
[[ $expected_plasma == "$(cd -- "$bundled_plasma" && find . -type f | sort)" ]]
# Sample input: version = "1.0.0" in crates/daemon/Cargo.toml.
repo_version=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' "$root/crates/daemon/Cargo.toml")
grep -Fq "\"Version\": \"$repo_version\"" "$bundled_plasma/metadata.json"
# The Omarchy plugin manager shows this version, and no other check reads it.
grep -Fq "\"version\": \"$repo_version\"" "$root/manifest.json"
# The Nix package repeats the bundle's GNOME extension file list, and no CI job builds the flake.
# Sample input: "$source/$extension"/{extension.js,quickSettings.js,shared.js,metadata.json,stylesheet.css} in common.sh.
gnome_files=$(grep -o '/{extension\.js[^}]*}' "$root/packaging/common.sh")
grep -Fq -- "$gnome_files" "$root/packaging/nix/package.nix"
bad_bundle="$fixture/corrupt/$name"
mkdir corrupt
cp -a -- "extracted/$name" "$bad_bundle"
printf 'corrupt\n' > "$bad_bundle/plugin/Panel.qml"
expect_error 'MANIFEST.sha256' "$bad_bundle/install.sh"
cp -- "extracted/$name/plugin/Panel.qml" "$bad_bundle/plugin/Panel.qml"
printf 'tampered\n' >> "$bad_bundle/licenses/third-party-licenses.txt"
expect_error 'MANIFEST.sha256' "$bad_bundle/install.sh"
cp -- "$bundle/licenses/third-party-licenses.txt" "$bad_bundle/licenses/third-party-licenses.txt"
printf 'stray\n' > "$bad_bundle/licenses/NOTICE"
expect_error 'MANIFEST.sha256' "$bad_bundle/install.sh"
rm -- "$bad_bundle/licenses/NOTICE"
ln -sf -- ../README.md "$bad_bundle/licenses/LICENSE"
expect_error 'unexpected bundle symlink' "$bad_bundle/install.sh"
cp --remove-destination -- "$bundle/licenses/LICENSE" "$bad_bundle/licenses/LICENSE"
ln -sf -- licenses/LICENSE "$bad_bundle/README.md"
expect_error 'unexpected bundle symlink' "$bad_bundle/install.sh"
cp --remove-destination -- "$bundle/README.md" "$bad_bundle/README.md"
manifest="$bad_bundle/MANIFEST.sha256"
mv -- "$bad_bundle/licenses/third-party-licenses.txt" "$fixture/third-party-licenses.txt"
grep -Fv -- '  licenses/third-party-licenses.txt' "$bundle/MANIFEST.sha256" > "$manifest"
expect_error 'licenses/third-party-licenses.txt' "$bad_bundle/install.sh"
mv -- "$fixture/third-party-licenses.txt" "$bad_bundle/licenses/third-party-licenses.txt"
printf 'stray\n' > "$bad_bundle/licenses/NOTICE"
notice_hash=$(cd -- "$bad_bundle" && sha256sum -- licenses/NOTICE)
# Sample input: <64 hex digits><two spaces>licenses/LICENSE, one line per bundle file.
while IFS= read -r line; do
    printf '%s\n' "$line"
    if [[ $line == *'  licenses/LICENSE' ]]; then printf '%s\n' "$notice_hash"; fi
done < "$bundle/MANIFEST.sha256" > "$manifest"
expect_error 'unexpected bundle file: licenses/NOTICE' "$bad_bundle/install.sh"
rm -- "$bad_bundle/licenses/NOTICE"
cp -- "$bundle/MANIFEST.sha256" "$manifest"
mkdir -- "$fixture/licences-aside"
mv -- "$bad_bundle/licenses/LICENSE" "$bad_bundle/licenses/third-party-licenses.txt" "$fixture/licences-aside"
expect_error 'licenses/LICENSE: No such file' "$bad_bundle/install.sh"
mv -- "$fixture/licences-aside/LICENSE" "$fixture/licences-aside/third-party-licenses.txt" "$bad_bundle/licenses"
ln -s -- no-such-notice "$bad_bundle/licenses/NOTICE"
# shellcheck disable=SC2016 # the inner shell expands its own arguments
expect_error 'unexpected bundle file: licenses/NOTICE' \
    bash -c 'cd -- "$1" && source "$2" && bundle_hashes' _ "$bad_bundle" "$root/packaging/common.sh"
remove_fixture_file "$bad_bundle/licenses/NOTICE"
for folder in licenses package; do
    mv -T -- "$bad_bundle/$folder" "$fixture/folder-aside"
    expect_error "bundle is missing the $folder folder" "$bad_bundle/install.sh"
    mv -T -- "$fixture/folder-aside" "$bad_bundle/$folder"
done
for folder in licenses plugin package; do
    printf 'hidden\n' > "$bad_bundle/$folder/.hidden"
    expect_error "unexpected bundle dot file: $folder/.hidden" "$bad_bundle/install.sh"
    remove_fixture_file "$bad_bundle/$folder/.hidden"
done
printf 'stray\n' > "$bad_bundle/package/extra"
expect_error 'unexpected bundle file: package/extra' "$bad_bundle/install.sh"
remove_fixture_file "$bad_bundle/package/extra"
mv -- "$bad_bundle/package/setup-user" "$fixture/setup-user-aside"
expect_error 'expected a regular file: package/setup-user' "$bad_bundle/install.sh"
# A named pipe would block the hash, so a regression times out instead of hanging the suite.
fifo_timeout_s=10
mkfifo -- "$bad_bundle/package/setup-user"
expect_error 'expected a regular file: package/setup-user' timeout "$fifo_timeout_s" "$bad_bundle/install.sh"
remove_fixture_file "$bad_bundle/package/setup-user"
mv -- "$fixture/setup-user-aside" "$bad_bundle/package/setup-user"
for file in podsd.service pods-setup.service setup-user; do
    printf 'tampered\n' >> "$bad_bundle/package/$file"
    expect_error 'MANIFEST.sha256 does not match the files' "$bad_bundle/install.sh"
    cp -- "$bundle/package/$file" "$bad_bundle/package/$file"
done
ln -sf -- ../install.sh "$bad_bundle/package/setup-user"
expect_error 'unexpected bundle symlink' "$bad_bundle/install.sh"
cp --remove-destination -- "$bundle/package/setup-user" "$bad_bundle/package/setup-user"
printf 'corrupt\n' >> "$bad_bundle/plasma-widget/$plasma_id/contents/ui/main.qml"
expect_error 'MANIFEST.sha256' "$bad_bundle/install.sh"
rm -- "$bad_bundle/VERSION"
expect_error 'bundle is missing VERSION' "$bad_bundle/install.sh"

printf '%s\n' 'Testing the third-party licence guard against a changed Cargo.lock'
stale="$fixture/stale"
mkdir -p -- "$stale/crates/daemon"
cp -a -- "$root"/{packaging,Cargo.lock,README.md,LICENSE,manifest.json,*.qml,*.js,preview.png} "$stale"
cp -- "$root/crates/daemon/Cargo.toml" "$stale/crates/daemon"
"$stale/packaging/third-party-licenses.sh" --check
expect_error 'unexpected argument: --verify' "$stale/packaging/third-party-licenses.sh" --check --verify
printf '\n[[package]]\nname = "unlisted"\nversion = "0.0.1"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n' >> "$stale/Cargo.lock"
expect_error 'is stale for' "$stale/packaging/package.sh" --binary "$fixture/pods-good" --output "$fixture/stale-dist"

printf '%s\n' 'Testing the third-party licence generator against cargo tree output'
generator="$fixture/generator"
mkdir -p -- "$generator/cargo-stub" "$generator/registry/dual-1.0.0" "$generator/registry/solo-2.0.0"
cp -a -- "$root"/{packaging,Cargo.lock} "$generator"
printf 'dual licence text\n' > "$generator/registry/dual-1.0.0/LICENSE-MIT"
printf 'solo licence text\n' > "$generator/registry/solo-2.0.0/LICENSE"
cat > "$generator/cargo-stub/cargo" <<'STUB'
#!/bin/sh
set -eu
case $1 in
    tree) cat -- "$FAKE_CARGO_TREE" ;;
    metadata) [ -n "${FAKE_CARGO_NO_METADATA:-}" ] || printf '{"manifest_path":"%s/registry/dual-1.0.0/Cargo.toml"},{"manifest_path":"%s/registry/solo-2.0.0/Cargo.toml"}\n' "$FAKE_CARGO_ROOT" "$FAKE_CARGO_ROOT" ;;
esac
STUB
chmod 0755 -- "$generator/cargo-stub/cargo"
fake_cargo=(env PATH="$generator/cargo-stub:$PATH" FAKE_CARGO_TREE="$generator/tree" FAKE_CARGO_ROOT="$generator")
printf 'dual v1.0.0|ISC AND (Apache-2.0 OR ISC)\ndual v1.0.0|ISC AND (Apache-2.0 OR ISC) (*)\npods v1.0.0 (%s/crates/daemon)|MIT\n' "$generator" > "$generator/tree"
"${fake_cargo[@]}" "$generator/packaging/third-party-licenses.sh"
generated="$generator/packaging/third-party-licenses.txt"
separators_per_crate=2
grep -Fqx -- 'dual 1.0.0 (ISC AND (Apache-2.0 OR ISC))' "$generated"
grep -Fqx -- 'dual licence text' "$generated"
[[ $(grep -cx -- '================================================================' "$generated") == "$separators_per_crate" ]]
"$generator/packaging/third-party-licenses.sh" --check
one_crate="$generator/one-crate.txt"
cp -- "$generated" "$one_crate"
printf 'dual v1.0.0|ISC AND (Apache-2.0 OR ISC)\nsolo v2.0.0|MIT\n' > "$generator/tree"
"${fake_cargo[@]}" "$generator/packaging/third-party-licenses.sh"
"${fake_cargo[@]}" "$generator/packaging/third-party-licenses.sh" --verify
two_crates="$generator/two-crates.txt"
cp -- "$generated" "$two_crates"
[[ $(< "$two_crates") == "$(< "$one_crate")"* && $(< "$two_crates") == *'solo licence text' ]]
cp -- "$one_crate" "$generated"
expect_error 'does not match a fresh generation' "${fake_cargo[@]}" "$generator/packaging/third-party-licenses.sh" --verify
cmp -- "$one_crate" "$generated"
header_lines=3
head -n "$header_lines" "$two_crates" > "$generated"
expect_error 'does not match a fresh generation' "${fake_cargo[@]}" "$generator/packaging/third-party-licenses.sh" --verify
leftover_scratch=$(find "$generator/packaging" -name '.third-party-licenses.*')
[[ -z $leftover_scratch ]]
printf 'pods v1.0.0 (%s/crates/daemon)|MIT\n' "$generator" > "$generator/tree"
expect_error 'cargo tree listed no crates' "${fake_cargo[@]}" "$generator/packaging/third-party-licenses.sh"
printf 'dual v1.0.0|MIT\ngit v0.1.0 (https://example.com/git#abc)|MIT\n' > "$generator/tree"
expect_error 'unsupported crate source: git v0.1.0' "${fake_cargo[@]}" "$generator/packaging/third-party-licenses.sh"
printf 'dual v1.0.0|MIT\nexternal v0.1.0 (/elsewhere/external)|MIT\n' > "$generator/tree"
expect_error 'unsupported crate source: external v0.1.0' "${fake_cargo[@]}" "$generator/packaging/third-party-licenses.sh"
mkdir -- "$generator/digest-stub"
printf '#!/bin/sh\nexit 42\n' > "$generator/digest-stub/sha256sum"
chmod 0755 -- "$generator/digest-stub/sha256sum"
printf 'dual v1.0.0|MIT\n' > "$generator/tree"
expect_error 'could not compute registry digest for' "${fake_cargo[@]}" PATH="$generator/digest-stub:$generator/cargo-stub:$PATH" \
    "$generator/packaging/third-party-licenses.sh"
printf 'header\nheader\nCargo.lock registry digest: \n' > "$generated"
expect_error 'could not compute registry digest for' env PATH="$generator/digest-stub:$PATH" \
    "$generator/packaging/third-party-licenses.sh" --check
expect_error 'listed no manifest paths for' "${fake_cargo[@]}" FAKE_CARGO_NO_METADATA=1 "$generator/packaging/third-party-licenses.sh"
mkdir -- "$generator/sort-stub"
cat > "$generator/sort-stub/sort" <<'STUB'
#!/bin/sh
set -eu
output=$("$FAKE_REAL_SORT" "$@")
[ -z "$output" ] || printf '%s\n' "$output"
case $output in */LICENSE-MIT*) exit 3 ;; esac
STUB
chmod 0755 -- "$generator/sort-stub/sort"
expect_error 'could not list licence files in' "${fake_cargo[@]}" PATH="$generator/sort-stub:$generator/cargo-stub:$PATH" \
    FAKE_REAL_SORT="$(command -v sort)" "$generator/packaging/third-party-licenses.sh"

printf '%s\n' 'Testing source checkout, legacy migration, and PATH idempotency'
expect_error 'missing executable' "$install" --binary "$fixture/no-such-binary"
expect_error 'requires one path' "$install" --binary
expect_error 'XDG_RUNTIME_DIR must be an absolute directory' env XDG_RUNTIME_DIR=relative "$install" --binary "$fixture/pods-good"
mkdir -p -- "$XDG_CONFIG_HOME/librepods" "$XDG_STATE_HOME/librepods" \
    "$plugin/io.github.thisisgm.omapods" "$(dirname -- "$shadow")" \
    "$(dirname -- "$default_shadow")" "$XDG_DATA_HOME/applications"
printf 'prefs\n' > "$XDG_CONFIG_HOME/librepods/prefs.json"
printf 'keys\n' > "$XDG_STATE_HOME/librepods/keys.json"
printf 'legacy plugin\n' > "$plugin/io.github.thisisgm.omapods/manifest.json"
printf 'ExecStart=%%h/.local/bin/librepods daemon\n' > "$(dirname -- "$shadow")/librepods.service"
mkdir -p -- "$HOME/.local/bin"
printf 'old binary\n' > "$HOME/.local/bin/librepods"
cp -- "$root/packaging/systemd/podsd.service" "$shadow"
cp -- "$root/packaging/systemd/podsd.service" "$default_shadow"
printf 'custom desktop\n' > "$XDG_DATA_HOME/applications/me.kavishdevar.librepods.desktop"
printf 'export KEEP=1\n' > "$HOME/.bashrc"
printf 'read-only zshrc\n' > "$HOME/.zshrc"
chmod 0444 -- "$HOME/.zshrc"
"$root/setup" --binary "$fixture/pods-good" > result.log 2>&1
[[ $(readlink -- "$app/current") == "$version" ]]
[[ $(readlink -- "$HOME/.local/bin/pods") == "$app/current/bin/pods" ]]
[[ $(readlink -- "$HOME/.local/bin/pods-ctl") == pods ]]
[[ $("$HOME/.local/bin/pods" --version) == "pods $version" ]]
[[ -f $unit && ! -e $shadow && ! -e $default_shadow && ! -e $(dirname -- "$shadow")/librepods.service ]]
[[ -f $XDG_STATE_HOME/pods/keys.json && -f $XDG_CONFIG_HOME/pods/prefs.json ]]
[[ ! -e $XDG_STATE_HOME/librepods && ! -e $XDG_CONFIG_HOME/librepods ]]
[[ ! -e $HOME/.local/bin/librepods ]]
[[ $(< "$XDG_DATA_HOME/applications/me.kavishdevar.librepods.desktop") == 'custom desktop' ]]
[[ $(readlink -- "$plugin/superwhisper.pods") == "$app/current/plugin" ]]
[[ ! -e $XDG_CONFIG_HOME/omarchy/plugins/superwhisper.pods ]]
[[ -f $plugin/superwhisper.pods/Panel.qml && ! -e $plugin/io.github.thisisgm.omapods ]]
cmp -- "$root/packaging/plugin/README.md" "$plugin/superwhisper.pods/README.md"
[[ $(readlink -- "$gnome_link") == "$app/current/gnome-extension/$gnome_uuid" ]]
[[ -f $gnome_link/extension.js && -f $gnome_link/quickSettings.js && -f $gnome_link/shared.js && -f $gnome_link/metadata.json && -f $gnome_link/stylesheet.css ]]
[[ $(readlink -- "$plasma_link") == "$app/current/plasma-widget/$plasma_id" ]]
cmp -- "$plasma_source/contents/ui/main.qml" "$plasma_link/contents/ui/main.qml"
grep -Fq 'Add Pods to a Plasma panel from Add Widgets' result.log
for model in buds pro max; do
    icon="pods-$model-symbolic.svg"
    cmp -- "$root/packaging/icons/$icon" "$status_icons/$icon"
    cmp -- "$status_icons/$icon" "$gnome_link/$icon"
    cmp -- "$status_icons/$icon" "extracted/$name/gnome-extension/$gnome_uuid/$icon"
done
grep -Fqx "gtk-update-icon-cache -q -t $XDG_DATA_HOME/icons/hicolor" "$TEST_COMMANDS"
grep -Fqx 'legacy plugin' "$HOME/.config"/omarchy/pods-legacy.*/io.github.thisisgm.omapods/manifest.json
grep -Fqx 'systemctl --user disable --now librepods.service' "$TEST_COMMANDS"
grep -Fqx 'omarchy plugin disable io.github.thisisgm.omapods' "$TEST_COMMANDS"
grep -Fqx 'omarchy-shell -q shell rescanPlugins' "$TEST_COMMANDS"
grep -Fq 'BlueZ experimental monitoring is off' result.log
# A home copy on Omarchy never updates, so the installer must name the package that does.
grep -Fq 'omarchy pkg add pods' result.log
[[ $(< "$HOME/.zshrc") == 'read-only zshrc' ]]
chmod 0644 -- "$HOME/.zshrc"
"$install" --binary "$fixture/pods-good"
[[ $(grep -Fxc -- "$marker" "$HOME/.bashrc") == 1 ]]
[[ $(grep -Fxc -- "$marker" "$HOME/.zshrc") == 1 ]]
[[ $(grep -Fxc 'omarchy plugin enable superwhisper.pods' "$TEST_COMMANDS") == 1 ]]
[[ $(grep -Fxc "gnome-extensions enable $gnome_uuid" "$TEST_COMMANDS") == 1 ]]
grep -Fqx -- "$marker" "$XDG_CONFIG_HOME/environment.d/60-pods-path.conf"
grep -Fqx -- "$marker" "$XDG_CONFIG_HOME/fish/conf.d/pods.fish"

printf '%s\n' 'Testing upgrade and rollback after a failed health check'
failed=$("$pack" --version "$upgrade" --binary "$fixture/pods-bad" --output "$fixture/failed-dist" --tree-only)
expect_error 'failed health check' "$failed/install.sh"
[[ $(readlink -- "$app/current") == "$version" && ! -e $app/$upgrade ]]
[[ $(readlink -- "$plasma_link") == "$app/current/plasma-widget/$plasma_id" && -f $plasma_link/metadata.json ]]
[[ ! -L $app/previous && $("$HOME/.local/bin/pods" --version) == "pods $version" ]]
[[ $(tail -n 1 "$TEST_COMMANDS") == "$version" ]]
good=$("$pack" --version "$upgrade" --binary "$fixture/pods-upgrade" --output "$fixture/upgrade-dist" --tree-only)
"$good/install.sh"
[[ $(readlink -- "$app/current") == "$upgrade" && $(readlink -- "$app/previous") == "$version" ]]
cmp -- "$root/packaging/plugin/README.md" "$plugin/superwhisper.pods/README.md"

printf '%s\n' 'Testing that a third version removes only the version folder it superseded'
third=1.2.0
write_binary "$fixture/pods-third" "$third" "$status"
write_binary "$fixture/pods-third-bad" "$third" 'schema_version but no JSON'
third_failed=$("$pack" --version "$third" --binary "$fixture/pods-third-bad" --output "$fixture/third-failed-dist" --tree-only)
expect_error 'failed health check' "$third_failed/install.sh"
# The rollback restores both links, so neither earlier version folder goes.
[[ $(readlink -- "$app/current") == "$upgrade" && $(readlink -- "$app/previous") == "$version" ]]
[[ -d $app/$version && -d $app/$upgrade && ! -e $app/$third ]]
third_good=$("$pack" --version "$third" --binary "$fixture/pods-third" --output "$fixture/third-dist" --tree-only)
# A previous link out of the app folder stops the install before it changes anything.
mkdir -- "$fixture/outside-version"
printf 'keep\n' > "$fixture/outside-version/sentinel"
ln -sfn -- "$fixture/outside-version" "$app/previous"
expect_error 'unexpected version symlink' "$third_good/install.sh"
[[ $(< "$fixture/outside-version/sentinel") == keep && -d $app/$version && -d $app/$upgrade ]]
[[ $(readlink -- "$app/current") == "$upgrade" && ! -e $app/$third ]]
ln -sfn -- "$version" "$app/previous"
# A folder staged by hand beside the versions is no folder this run superseded.
mkdir -- "$app/$version-test"
"$third_good/install.sh"
[[ $(readlink -- "$app/current") == "$third" && $(readlink -- "$app/previous") == "$upgrade" ]]
[[ ! -e $app/$version && -d $app/$upgrade && -d $app/$third && -d $app/$version-test ]]
remove_fixture_tree "$app/$version-test"
# The same version again moves no link, so the folder previous names stays.
"$third_good/install.sh"
[[ $(readlink -- "$app/previous") == "$upgrade" && -d $app/$upgrade && -d $app/$third ]]
# A downgrade makes the folder previous named the new current, so it stays.
"$good/install.sh"
[[ $(readlink -- "$app/current") == "$upgrade" && $(readlink -- "$app/previous") == "$third" ]]
[[ -d $app/$upgrade && -d $app/$third ]]

printf '%s\n' 'Testing uninstall ownership, state retention, and purge boundaries'
mkdir -p -- outside
printf 'outside\n' > outside/keys.json
expect_error 'refusing to purge state outside HOME' env XDG_STATE_HOME="$fixture/outside" "$uninstall" --purge
expect_error 'refusing to purge state outside HOME' env PODS_TEST_STATE_DIR="$fixture/outside" "$uninstall" --purge
[[ -f $unit && -f outside/keys.json ]]
printf 'custom PATH file\n' >> "$XDG_CONFIG_HOME/fish/conf.d/pods.fish"
touch "$XDG_RUNTIME_DIR/pods.sock"
printf 'custom icon\n' > "$status_icons/pods-max-symbolic.svg"
run_start=$(wc -l < "$TEST_COMMANDS")
"$root/setup" --uninstall
run_commands=$(tail -n "+$((run_start + 1))" "$TEST_COMMANDS")
grep -Fqx 'systemctl --user disable --now podsd.service' <<< "$run_commands"
[[ ! -f $XDG_RUNTIME_DIR/podsd.service.active && ! -f $XDG_RUNTIME_DIR/podsd.service.enabled ]]
[[ -f $XDG_STATE_HOME/pods/keys.json && ! -e $unit && ! -e $app && ! -e $XDG_RUNTIME_DIR/pods.sock ]]
[[ -f $XDG_CONFIG_HOME/pods/prefs.json && -d $XDG_DATA_HOME/pods ]]
[[ ! -L $HOME/.local/bin/pods && ! -L $HOME/.local/bin/pods-ctl && ! -L $plugin/superwhisper.pods ]]
[[ ! -L $gnome_link && ! -e $status_icons/pods-buds-symbolic.svg && ! -e $status_icons/pods-pro-symbolic.svg ]]
[[ ! -L $plasma_link && ! -e $plasma_link ]]
grep -Fqx "gnome-extensions disable $gnome_uuid" "$TEST_COMMANDS"
grep -Fqx 'custom icon' "$status_icons/pods-max-symbolic.svg"
rm -- "$status_icons/pods-max-symbolic.svg"
[[ ! -e $XDG_CONFIG_HOME/environment.d/60-pods-path.conf ]]
grep -Fqx 'custom PATH file' "$XDG_CONFIG_HOME/fish/conf.d/pods.fish"
grep -Fqx 'export KEEP=1' "$HOME/.bashrc"
if grep -Fqx -- "$marker" "$HOME/.bashrc"; then exit 1; fi
"$uninstall" --purge
[[ ! -e $XDG_STATE_HOME/pods && -f outside/keys.json ]]
# The settings migrated from librepods and the emptied data folder go with a purge too.
[[ ! -e $XDG_CONFIG_HOME/pods && ! -e $XDG_DATA_HOME/pods ]]
mkdir -p -- "$XDG_STATE_HOME/pods" "$fixture/outside-state"
printf 'inside\n' > "$XDG_STATE_HOME/pods/keys.json"
ln -s -- "$XDG_STATE_HOME/pods" "$fixture/outside-state/pods"
expect_error 'refusing to purge through a state link' env XDG_STATE_HOME="$fixture/outside-state" "$uninstall" --purge
[[ -L $fixture/outside-state/pods && -f $XDG_STATE_HOME/pods/keys.json ]]
remove_fixture_tree "$fixture/outside-state"
remove_fixture_tree "$XDG_STATE_HOME/pods"

printf '%s\n' 'Testing purge with a Pods state link to a directory inside HOME'
mkdir -- "$HOME/keep"
printf 'unrelated file\n' > "$HOME/keep/sentinel"
ln -s -- "$HOME/keep" "$XDG_STATE_HOME/pods"
expect_error 'refusing to purge through a state link' "$uninstall" --purge
[[ -L $XDG_STATE_HOME/pods && $(< "$HOME/keep/sentinel") == 'unrelated file' ]]
remove_fixture_file "$XDG_STATE_HOME/pods"

printf '%s\n' 'Testing purge with a plain file at the state path'
printf 'not a folder\n' > "$XDG_STATE_HOME/pods"
expect_error 'refusing to purge a state path that is not a directory' "$uninstall" --purge
[[ $(< "$XDG_STATE_HOME/pods") == 'not a folder' ]]
remove_fixture_file "$XDG_STATE_HOME/pods"

printf '%s\n' 'Testing purge with a settings link and with settings outside HOME'
mkdir -- "$HOME/settings"
printf 'prefs\n' > "$HOME/settings/prefs.json"
ln -s -- "$HOME/settings" "$XDG_CONFIG_HOME/pods"
"$uninstall" --purge > result.log 2>&1
[[ -L $XDG_CONFIG_HOME/pods && -f $HOME/settings/prefs.json ]]
grep -Fq "kept settings in $XDG_CONFIG_HOME/pods" result.log
remove_fixture_file "$XDG_CONFIG_HOME/pods"
remove_fixture_tree "$HOME/settings"
mkdir -p -- "$fixture/outside-config/pods"
printf 'prefs\n' > "$fixture/outside-config/pods/prefs.json"
env XDG_CONFIG_HOME="$fixture/outside-config" "$uninstall" --purge > result.log 2>&1
[[ -f $fixture/outside-config/pods/prefs.json ]]
remove_fixture_tree "$fixture/outside-config"

printf '%s\n' 'Testing that PATH cleanup needs no cmp and keeps files with extra newlines or NULs'
remove_fixture_file "$XDG_CONFIG_HOME/fish/conf.d/pods.fish"
"$install" --binary "$fixture/pods-good"
mkdir -- no-cmp
printf '#!/bin/sh\nprintf "cmp was called\\n" >&2\nexit 127\n' > no-cmp/cmp
chmod 0755 -- no-cmp/cmp
printf '\n' >> "$XDG_CONFIG_HOME/environment.d/60-pods-path.conf"
printf '\0' >> "$XDG_CONFIG_HOME/fish/conf.d/pods.fish"
PATH="$fixture/no-cmp:$PATH" "$uninstall" > result.log 2>&1
if grep -Fq 'cmp was called' result.log; then exit 1; fi
[[ -f $XDG_CONFIG_HOME/environment.d/60-pods-path.conf && -f $XDG_CONFIG_HOME/fish/conf.d/pods.fish ]]
if grep -Fqx -- "$marker" "$HOME/.bashrc"; then exit 1; fi
remove_fixture_file "$XDG_CONFIG_HOME/environment.d/60-pods-path.conf"
remove_fixture_file "$XDG_CONFIG_HOME/fish/conf.d/pods.fish"
"$install" --binary "$fixture/pods-good"
PATH="$fixture/no-cmp:$PATH" "$uninstall" > result.log 2>&1
if grep -Fq 'cmp was called' result.log; then exit 1; fi
[[ ! -e $XDG_CONFIG_HOME/environment.d/60-pods-path.conf && ! -e $XDG_CONFIG_HOME/fish/conf.d/pods.fish ]]

printf '%s\n' 'Testing bundle web install via loopback, checksum refusal, and archive path refusal'
cp -a -- fixture-dist web
python3 - "$fixture/web" "$fixture/port" > server.log 2>&1 <<'PY' &
import functools
import http.server
import pathlib
import sys

handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=sys.argv[1])
with http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
    pathlib.Path(sys.argv[2]).write_text(str(server.server_port))
    server.serve_forever()
PY
server=$!
startup_checks=100
for ((i=0; i<startup_checks; i++)); do
    [[ ! -f port ]] || break
    kill -0 "$server"
    sleep 0.1
done
PODS_BASE_URL="http://127.0.0.1:$(< port)"
export PODS_BASE_URL
web_install="$root/packaging/web-install.sh"
sh "$web_install" --version "v$version" --dry-run | grep -Fq "Would download $PODS_BASE_URL/$archive"
expect_error 'PODS_BASE_URL must be a loopback' env PODS_BASE_URL=https://example.test sh "$web_install" --version "$version"
expect_error 'PODS_BASE_URL needs a numeric port' env PODS_BASE_URL='http://127.0.0.1:80@attacker.example:8080' sh "$web_install" --version "$version"
expect_error 'invalid version' sh "$web_install" --version '../bad'
mkdir -p -- redirect-stub
cat > redirect-stub/curl <<'STUB'
#!/bin/sh
set -eu
out=
write_out=0
url=
while [ "$#" -gt 0 ]; do
    case "$1" in
        --output) out=$2; shift ;;
        --write-out) write_out=1; shift ;;
        -q|--globoff|--fail|--silent|--show-error) ;;
        --proto|--tlsv1.2|--max-time) [ "$1" = --tlsv1.2 ] || shift ;;
        *) url=$1 ;;
    esac
    shift
done
if [ "$write_out" -eq 1 ]; then
    case "$url" in
        https://github.com/superultrainc/pods/releases/download/v*/pods-linux-*.sha256)
            printf '%s' "$PODS_STUB_REDIRECT_BASE/sha256"
            ;;
        https://github.com/superultrainc/pods/releases/download/v*/pods-linux-*.tar.zst)
            printf '%s' "$PODS_STUB_REDIRECT_BASE/archive"
            ;;
        *) exit 22 ;;
    esac
else
    case "$url" in
        */sha256) cp -- "$PODS_STUB_SHA" "$out" ;;
        */archive) cp -- "$PODS_STUB_ARCHIVE" "$out" ;;
        *) exit 22 ;;
    esac
fi
STUB
chmod 0755 -- redirect-stub/curl
expect_error 'unexpected asset redirect host' env -u PODS_BASE_URL PATH="$fixture/redirect-stub:$PATH" \
    PODS_STUB_REDIRECT_BASE='https://evil.example/github-production-release-asset/123456' \
    PODS_STUB_ARCHIVE="$fixture/fixture-dist/$archive" PODS_STUB_SHA="$fixture/fixture-dist/$archive.sha256" \
    sh "$web_install" --version "$version"
printf -v redirect_cmd 'sh %q --version %q' "$web_install" "$version"
env -u PODS_BASE_URL PATH="$fixture/redirect-stub:$PATH" \
    PODS_STUB_REDIRECT_BASE='https://release-assets.githubusercontent.com/github-production-release-asset/123456' \
    PODS_STUB_ARCHIVE="$fixture/fixture-dist/$archive" PODS_STUB_SHA="$fixture/fixture-dist/$archive.sha256" \
    script -qe -c "$redirect_cmd" /dev/null < /dev/null
[[ $("$HOME/.local/bin/pods" --version) == "pods $version" ]]
"$root/setup" --uninstall --keep-keys
mkdir -p -- "$plugin/io.github.thisisgm.omapods"
printf 'already disabled\n' > "$plugin/io.github.thisisgm.omapods/manifest.json"
cp -- stubs/omarchy stubs/omarchy.orig
cat > stubs/omarchy <<'STUB'
#!/bin/sh
printf 'omarchy %s\n' "$*" >> "$TEST_COMMANDS"
if [ "$1 $2 $3" = 'plugin disable io.github.thisisgm.omapods' ]; then exit 1; fi
STUB
chmod 0755 -- stubs/omarchy
"$install" --binary "$fixture/pods-good" 2> legacy-disable.log
grep -Fq 'could not disable legacy plugin io.github.thisisgm.omapods' legacy-disable.log
[[ ! -e $plugin/io.github.thisisgm.omapods && -f $plugin/superwhisper.pods/Panel.qml ]]
"$root/setup" --uninstall --keep-keys
mkdir -p -- "$plugin/io.github.thisisgm.omapods"
printf 'keep me on failure\n' > "$plugin/io.github.thisisgm.omapods/manifest.json"
cat > stubs/omarchy <<'STUB'
#!/bin/sh
printf 'omarchy %s\n' "$*" >> "$TEST_COMMANDS"
if [ "$1 $2 $3" = 'plugin enable superwhisper.pods' ]; then exit 1; fi
if [ "$1 $2 $3" = 'plugin disable superwhisper.pods' ] && [ -f "$XDG_RUNTIME_DIR/widget-disable-fails" ]; then exit 1; fi
if [ "$1 $2 $3" = 'plugin enable io.github.thisisgm.omapods' ]; then
    if [ ! -f "$XDG_RUNTIME_DIR/legacy-enable-attempt" ]; then
        touch "$XDG_RUNTIME_DIR/legacy-enable-attempt"
        exit 1
    fi
fi
STUB
chmod 0755 -- stubs/omarchy
run_start=$(wc -l < "$TEST_COMMANDS")
expect_error 'Omarchy could not enable superwhisper.pods' "$install" --binary "$fixture/pods-good"
[[ ! -e $app/current && ! -e $unit && ! -L $HOME/.local/bin/pods ]]
[[ ! -f $XDG_RUNTIME_DIR/podsd.service.active && ! -f $XDG_RUNTIME_DIR/podsd.service.enabled ]]
[[ ! -e $plugin/superwhisper.pods && -f $plugin/io.github.thisisgm.omapods/manifest.json ]]
# The widget steps come before the daemon starts, so a daemon that never ran wrote nothing.
run_commands=$(tail -n "+$((run_start + 1))" "$TEST_COMMANDS")
if grep -Eq '^systemctl --user (enable|disable|start|restart|stop) podsd\.service$' <<< "$run_commands"; then exit 1; fi
grep -Fqx 'keep me on failure' "$plugin/io.github.thisisgm.omapods/manifest.json"
if grep -Fq 'could not disable widget superwhisper.pods' result.log; then exit 1; fi
grep -Fqx 'omarchy plugin disable superwhisper.pods' <<< "$run_commands"
[[ $(grep -Fxc 'omarchy plugin enable io.github.thisisgm.omapods' "$TEST_COMMANDS") == 2 ]]
remove_fixture_tree "$plugin/io.github.thisisgm.omapods"
# Without a legacy widget, the same failure must still bring back the librepods unit it stopped.
legacy_unit="$(dirname -- "$shadow")/librepods.service"
printf 'ExecStart=%%h/.local/bin/librepods daemon\n' > "$legacy_unit"
printf 'old binary\n' > "$HOME/.local/bin/librepods"
touch "$XDG_RUNTIME_DIR/librepods.service.enabled" "$XDG_RUNTIME_DIR/librepods.service.active"
# A rollback whose widget disable fails says so and still restores everything else.
touch "$XDG_RUNTIME_DIR/widget-disable-fails"
run_start=$(wc -l < "$TEST_COMMANDS")
expect_error 'Omarchy could not enable superwhisper.pods' "$install" --binary "$fixture/pods-good"
grep -Fq 'pods: could not disable widget superwhisper.pods' result.log
remove_fixture_file "$XDG_RUNTIME_DIR/widget-disable-fails"
# This failed install must have stopped librepods itself and then started it again.
run_commands=$(tail -n "+$((run_start + 1))" "$TEST_COMMANDS")
grep -Fqx 'systemctl --user disable --now librepods.service' <<< "$run_commands"
grep -Fqx 'systemctl --user start librepods.service' <<< "$run_commands"
[[ -f $legacy_unit && -f $HOME/.local/bin/librepods && ! -e $app/current ]]
[[ -f $XDG_RUNTIME_DIR/librepods.service.enabled && -f $XDG_RUNTIME_DIR/librepods.service.active ]]
remove_fixture_file "$legacy_unit"
remove_fixture_file "$HOME/.local/bin/librepods"
remove_fixture_file "$XDG_RUNTIME_DIR/librepods.service.enabled"
remove_fixture_file "$XDG_RUNTIME_DIR/librepods.service.active"
mv -f -- stubs/omarchy.orig stubs/omarchy
"$root/setup" --uninstall --keep-keys
sha_name="$archive.sha256"
printf '%064d  %s\n' 0 "$archive" > "web/$sha_name"
expect_error 'SHA-256 mismatch' sh "$web_install" --version "$version"
mkdir -p -- unsafe
touch unsafe/benign
tar --zstd --transform='s|^benign$|../outside/keys.json|' -cf "web/$archive" -C unsafe benign
(cd -- web && sha256sum -- "$archive" > "$sha_name")
expect_error 'unsafe archive path' sh "$web_install" --version "$version"
rm -- "web/$archive"
ln -s -- ../outside/keys.json unsafe/link
tar --zstd --transform="s|^link$|$name/plugin/Panel.qml|" -cf "web/$archive" -C unsafe link
(cd -- web && sha256sum -- "$archive" > "$sha_name")
expect_error 'unsafe archive entry type' sh "$web_install" --version "$version"
rm -- "web/$archive" unsafe/link
tar --zstd --transform="s|^benign$|$name/plasma-widget/$plasma_id/contents/ui/../../../../outside.qml|" \
    -cf "web/$archive" -C unsafe benign
(cd -- web && sha256sum -- "$archive" > "$sha_name")
expect_error 'unsafe archive path' sh "$web_install" --version "$version"
rm -- "web/$archive"
tar --zstd --transform="s|^benign$|$name/plasma-widget/$plasma_id/contents/extra.sh|" -cf "web/$archive" -C unsafe benign
(cd -- web && sha256sum -- "$archive" > "$sha_name")
expect_error 'unsafe archive path' sh "$web_install" --version "$version"
rm -- "$fixture/web/$archive"
tar --zstd --transform="s|^benign$|$name/licenses/NOTICE|" -cf "web/$archive" -C unsafe benign
(cd -- web && sha256sum -- "$archive" > "$sha_name")
expect_error 'unsafe archive path' sh "$web_install" --version "$version"
rm -- "$fixture/web/$archive"
tar --zstd --transform="s|^benign$|$name/package/extra|" -cf "web/$archive" -C unsafe benign
(cd -- web && sha256sum -- "$archive" > "$sha_name")
expect_error 'unsafe archive path' sh "$web_install" --version "$version"
remove_fixture_file "$fixture/web/$archive"
tar --zstd --transform="s|^benign$|$name/package/.setup-user|" -cf "web/$archive" -C unsafe benign
(cd -- web && sha256sum -- "$archive" > "$sha_name")
expect_error 'unsafe archive path' sh "$web_install" --version "$version"
remove_fixture_file "$fixture/web/$archive"
tar --zstd --transform="s|^benign$|$name/plugin/NOTES.md|" -cf "web/$archive" -C unsafe benign
(cd -- web && sha256sum -- "$archive" > "$sha_name")
expect_error 'unsafe archive path' sh "$web_install" --version "$version"
remove_fixture_file "$fixture/web/$archive"
tampered="$fixture/package-tampered"
mkdir -- "$tampered"
cp -a -- "$bundle" "$tampered/$name"
printf 'tampered\n' >> "$tampered/$name/package/setup-user"
tar --zstd --owner=0 --group=0 --numeric-owner -cf "web/$archive" -C "$tampered" "$name"
(cd -- web && sha256sum -- "$archive" > "$sha_name")
printf -v terminal_cmd 'sh %q --version %q' "$web_install" "$version"
expect_error 'MANIFEST.sha256 does not match the files' script -qe -c "$terminal_cmd" /dev/null < /dev/null
missing="$fixture/licence-missing"
mkdir -- "$missing"
cp -a -- "$bundle" "$missing/$name"
rm -- "$missing/$name/licenses/third-party-licenses.txt"
grep -Fv -- '  licenses/third-party-licenses.txt' "$bundle/MANIFEST.sha256" > "$missing/$name/MANIFEST.sha256"
tar --zstd --owner=0 --group=0 --numeric-owner -cf "web/$archive" -C "$missing" "$name"
(cd -- web && sha256sum -- "$archive" > "$sha_name")
expect_error 'licenses/third-party-licenses.txt' script -qe -c "$terminal_cmd" /dev/null < /dev/null
cp -- "fixture-dist/$archive" "fixture-dist/$sha_name" web/
script -qe -c "$terminal_cmd" /dev/null < /dev/null
[[ $("$HOME/.local/bin/pods" --version) == "pods $version" ]]
cmp -- "$root/LICENSE" "$app/current/licenses/LICENSE"
cmp -- "$root/packaging/third-party-licenses.txt" "$app/current/licenses/third-party-licenses.txt"
cmp -- "$root/packaging/plugin/README.md" "$app/current/plugin/README.md"
[[ ! -e $app/current/README.md ]]
[[ -f outside/keys.json && $(< outside/keys.json) == outside ]]
"$root/setup" --uninstall --keep-keys

printf '%s\n' 'Testing Plasma widget rollback, user installs, and desktops without Plasma'
expect_error 'failed health check' env XDG_CURRENT_DESKTOP=KDE "$failed/install.sh"
[[ ! -L $plasma_link && ! -e $app/current ]]
mkdir -p -- "$plasma_link/contents"
printf 'user widget\n' > "$plasma_link/metadata.json"
XDG_CURRENT_DESKTOP=KDE "$install" --binary "$fixture/pods-good" > result.log 2>&1
grep -Fq "keeping existing Plasma widget at $plasma_link" result.log
"$uninstall"
[[ -d $plasma_link && ! -L $plasma_link && $(< "$plasma_link/metadata.json") == 'user widget' ]]
remove_fixture_tree "$plasma_link"
mv -- stubs/plasmashell stubs/plasmashell.off
"$install" --binary "$fixture/pods-good"
[[ ! -e $plasma_link && ! -L $plasma_link ]]
"$uninstall"
XDG_CURRENT_DESKTOP=KDE "$install" --binary "$fixture/pods-good"
[[ $(readlink -- "$plasma_link") == "$app/current/plasma-widget/$plasma_id" ]]
"$uninstall"
[[ ! -L $plasma_link ]]
mv -- stubs/plasmashell.off stubs/plasmashell

printf '%s\n' 'Testing source build dispatch and non-interactive service mode'
checkout="$fixture/source"
mkdir -p -- "$checkout/crates/daemon"
cp -a -- "$root/packaging" "$root"/{LICENSE,setup,manifest.json,*.qml,*.js,preview.png} "$checkout"
if find "$checkout" -type l | grep -q .; then exit 1; fi
cp -- "$root/crates/daemon/Cargo.toml" "$checkout/crates/daemon"
export PODS_TEST_BINARY="$fixture/pods-good"
cat > stubs/cargo <<'STUB'
#!/bin/sh
set -eu
[ "$*" = "build --release --locked -p pods --target-dir $PWD/target" ] || exit 1
install -Dm755 "$PODS_TEST_BINARY" "$PWD/target/release/pods"
STUB
chmod 0755 -- stubs/cargo
cp -- "$HOME/.bashrc" before.bashrc
calls_before=$(grep -c '^systemctl ' "$TEST_COMMANDS")
INVOCATION_ID=test PODS_SKIP_SERVICE=1 "$checkout/setup" --from-source
cmp -- before.bashrc "$HOME/.bashrc"
[[ $(grep -c '^systemctl ' "$TEST_COMMANDS") == "$calls_before" ]]
PODS_SKIP_SERVICE=1 "$checkout/setup" --uninstall
PODS_SKIP_SERVICE=1 PODS_TEST_GNOME_ENABLE_FAIL=1 XDG_CONFIG_HOME="$XDG_DATA_HOME" \
    "$install" --binary "$fixture/pods-good" > result.log 2>&1
[[ -f $XDG_DATA_HOME/systemd/user/podsd.service && -L $gnome_link ]]
grep -Fq 'log out and back in, then enable' result.log
PODS_SKIP_SERVICE=1 XDG_CONFIG_HOME="$XDG_DATA_HOME" "$uninstall"
[[ ! -e $XDG_DATA_HOME/systemd/user/podsd.service ]]

printf '%s\n' 'Testing the hand over to the Omarchy package'
handover="$fixture/handover"
mkdir -p -- "$handover"/{base,omarchy,pacman,curl}
for tool in uname cut grep tar zstd sha256sum bash cmp diff find flock; do
    ln -s -- "$(command -v "$tool")" "$handover/base/$tool"
done
cat > "$handover/omarchy/omarchy" <<'STUB'
#!/bin/sh
printf '%s\n' "omarchy $*" >> "$HANDOVER_LOG"
exit "${PODS_TEST_OMARCHY_STATUS:-0}"
STUB
cat > "$handover/pacman/pacman" <<'STUB'
#!/bin/sh
[ "${LC_ALL:-}" = C ] || exit 9
case "$*" in
    '-Sl omarchy')
        printf '%s\n' "${PODS_TEST_LISTING:-}"
        [ "${PODS_TEST_SYNC_FAIL:-0}" = 0 ] || exit 1
        ;;
    '-Q pods')
        [ "${PODS_TEST_INSTALLED:-0}" = 1 ] || exit 1
        printf 'pods 1.0.0-1\n'
        ;;
    '-Qo /usr/bin/pods')
        if [ -z "${PODS_TEST_OWNER:-}" ]; then
            printf 'error: No package owns /usr/bin/pods\n' >&2
            exit 1
        fi
        printf '/usr/bin/pods is owned by %s\n' "$PODS_TEST_OWNER"
        ;;
    *) exit 8 ;;
esac
STUB
cat > "$handover/curl/curl" <<'STUB'
#!/bin/sh
printf '%s\n' "curl $*" >> "$HANDOVER_LOG"
exit 22
STUB
chmod 0755 -- "$handover"/{omarchy,pacman,curl}/*
export HANDOVER_LOG="$handover/calls.log"
all_stubs="$handover/omarchy:$handover/pacman:$handover/curl:$handover/base"
listed='omarchy superwhisper-bin 1.3.1-1
omarchy pods 1.0.0-1
omarchy flea 0.4.3-1 [installed]'
sentence='Pods installs from the Omarchy package, and updates come with omarchy update.'
shell=$(command -v sh)
# Usage: web_run PATH [NAME=VALUE ...] [-- INSTALLER ARGUMENTS], always without PODS_BASE_URL.
web_run() {
    local path=$1
    local -a assignments=()
    shift
    while (($#)) && [[ $1 != -- ]]; do
        assignments+=("$1")
        shift
    done
    if (($#)); then shift; fi
    : > "$HANDOVER_LOG"
    env -u PODS_BASE_URL LC_ALL=C.UTF-8 PATH="$path" "${assignments[@]}" "$shell" "$web_install" "$@"
}
# Passes when the web installer took today's path: it asked GitHub for the latest release and never called omarchy.
expect_todays_path() {
    expect_error 'could not resolve the latest Pods release' web_run "$@"
    grep -Fqx "curl -q --globoff --fail --silent --show-error --proto =https --tlsv1.2 --max-time 120 --output /dev/null --write-out %{redirect_url} https://github.com/superultrainc/pods/releases/latest" "$HANDOVER_LOG"
    if grep -q '^omarchy ' "$HANDOVER_LOG"; then return 1; fi
}

for status in 0 7; do
    result=0
    web_run "$all_stubs" PODS_TEST_LISTING="$listed" PODS_TEST_OMARCHY_STATUS="$status" > result.log 2>&1 || result=$?
    ((result == status))
    printf '%s\n' "$sentence" | cmp -- - result.log
    printf 'omarchy pkg add pods\n' | cmp -- - "$HANDOVER_LOG"
done
web_run "$all_stubs" PODS_TEST_LISTING="$listed" -- --dry-run > result.log 2>&1
printf '%s\nWould run omarchy pkg add pods\n' "$sentence" | cmp -- - result.log
[[ ! -s $HANDOVER_LOG ]]
# The last line arrives late, so a hand over that leaves before reading it breaks the writer's pipe.
: > "$HANDOVER_LOG"
late_line_delay=1
{ head -n -1 -- "$web_install"; sleep "$late_line_delay"; tail -n 1 -- "$web_install"; } |
    env -u PODS_BASE_URL LC_ALL=C.UTF-8 PATH="$all_stubs" PODS_TEST_LISTING="$listed" "$shell" > result.log 2>&1
printf '%s\n' "$sentence" | cmp -- - result.log
printf 'omarchy pkg add pods\n' | cmp -- - "$HANDOVER_LOG"
expect_todays_path "$all_stubs" PODS_TEST_LISTING='extra pods 3.3.0-1'
expect_todays_path "$all_stubs" PODS_TEST_LISTING='omarchy pods-extra 1.0-1'
expect_todays_path "$all_stubs" PODS_TEST_LISTING='omarchy pod 1.0-1'
expect_todays_path "$all_stubs" PODS_TEST_LISTING='omarchy superwhisper-bin 1.3.1-1'
expect_todays_path "$all_stubs" PODS_TEST_LISTING="$listed" PODS_TEST_SYNC_FAIL=1
expect_todays_path "$handover/omarchy:$handover/curl:$handover/base" PODS_TEST_LISTING="$listed"
expect_todays_path "$handover/pacman:$handover/curl:$handover/base" PODS_TEST_LISTING="$listed"
web_run "$all_stubs" PODS_TEST_LISTING="$listed" -- --version "v$version" --dry-run > result.log 2>&1
printf 'Would download %s and %s.sha256\n' "https://github.com/superultrainc/pods/releases/download/v$version/$archive" \
    "https://github.com/superultrainc/pods/releases/download/v$version/$archive" | cmp -- - result.log
[[ ! -s $HANDOVER_LOG ]]
: > "$HANDOVER_LOG"
expect_error '--version is required with PODS_BASE_URL' env LC_ALL=C.UTF-8 PATH="$all_stubs" PODS_TEST_LISTING="$listed" "$shell" "$web_install"
[[ ! -s $HANDOVER_LOG ]]

"$install" --binary "$fixture/pods-good"
# Captures every name, mode, size, nanosecond modify time and byte below the home fixture; access and change times stay out, as a read moves the first.
home_snapshot() {
    tar --format=posix --pax-option=delete=atime,delete=ctime --sort=name --numeric-owner -C "$fixture" -cf - home | sha256sum
}
home_before=$(home_snapshot)
commands_before=$(wc -l < "$TEST_COMMANDS")
expect_error 'pods: the pods package owns Pods on this machine, so update it with omarchy update and remove it with omarchy pkg drop pods' \
    env LC_ALL=C.UTF-8 PATH="$handover/pacman:$PATH" PODS_TEST_INSTALLED=1 PODS_TEST_OWNER='pods 1.0.0-1' "$install" --binary "$fixture/pods-good"
[[ $(< result.log) == 'pods: the pods package owns Pods on this machine, so update it with omarchy update and remove it with omarchy pkg drop pods' ]]
[[ $(home_snapshot) == "$home_before" && $(wc -l < "$TEST_COMMANDS") == "$commands_before" ]]
# A purge would delete the package's setup marker, so the next login would enable a daemon the user disabled.
mkdir -p -- "$XDG_CONFIG_HOME/pods" "$XDG_STATE_HOME/pods"
touch -- "$XDG_CONFIG_HOME/pods/package-setup.done"
printf 'prefs\n' > "$XDG_CONFIG_HOME/pods/prefs.json"
printf 'keys\n' > "$XDG_STATE_HOME/pods/keys.json"
home_before=$(home_snapshot)
commands_before=$(wc -l < "$TEST_COMMANDS")
expect_error 'Remove it with omarchy pkg drop pods' \
    env LC_ALL=C.UTF-8 PATH="$handover/pacman:$PATH" PODS_TEST_INSTALLED=1 PODS_TEST_OWNER='pods 1.0.0-1' "$uninstall" --purge
[[ $(home_snapshot) == "$home_before" && $(wc -l < "$TEST_COMMANDS") == "$commands_before" ]]
remove_fixture_tree "$XDG_CONFIG_HOME/pods"
remove_fixture_tree "$XDG_STATE_HOME/pods"
"$uninstall"
for owner in '' 'pods-extra 1.0-1' 'other 2.0-1'; do
    env LC_ALL=C.UTF-8 PATH="$handover/pacman:$PATH" PODS_TEST_INSTALLED=1 PODS_TEST_OWNER="$owner" "$install" --binary "$fixture/pods-good"
    [[ $("$HOME/.local/bin/pods" --version) == "pods $version" ]]
    "$uninstall"
done
env LC_ALL=C.UTF-8 PATH="$handover/pacman:$PATH" PODS_TEST_INSTALLED=0 PODS_TEST_OWNER='pods 1.0.0-1' "$install" --binary "$fixture/pods-good"
[[ $("$HOME/.local/bin/pods" --version) == "pods $version" ]]
"$uninstall"

printf '%s\n' 'Testing a home folder whose path holds a space'
spaced="$fixture/home with space"
mkdir -p -- "$spaced"
spaced_env=(env HOME="$spaced" XDG_CONFIG_HOME="$spaced/config" XDG_DATA_HOME="$spaced/data" XDG_STATE_HOME="$spaced/state" PODS_SKIP_SERVICE=1)
"${spaced_env[@]}" "$install" --binary "$fixture/pods-good" > result.log 2>&1
[[ $(readlink -- "$spaced/.local/bin/pods") == "$spaced/data/pods/app/current/bin/pods" ]]
[[ $("$spaced/.local/bin/pods" --version) == "pods $version" ]]
# shellcheck disable=SC2016 # the rc file's own text, matched literally
grep -Fqx 'export PATH="$HOME/.local/bin:$PATH"' "$spaced/.bashrc"
"${spaced_env[@]}" "$uninstall"
[[ ! -e $spaced/data/pods/app && ! -L $spaced/.local/bin/pods ]]

printf '%s\n' 'Testing that uninstall leaves a separately managed daemon alone'
printf '[Service]\nExecStart=/usr/bin/true\n' > "$fixture/separately-managed.service"
ln -s -- "$fixture/separately-managed.service" "$unit"
# An install would replace the other tool's unit link with a plain file.
home_before=$(home_snapshot)
commands_before=$(wc -l < "$TEST_COMMANDS")
expect_error "another tool manages podsd.service at $unit" env PODS_SKIP_PACKAGES=0 "$install" --binary "$fixture/pods-good"
[[ $(home_snapshot) == "$home_before" && -L $unit && $(wc -l < "$TEST_COMMANDS") == "$commands_before" ]]
touch "$XDG_RUNTIME_DIR/pods.sock"
before=$(grep -c '^systemctl ' "$TEST_COMMANDS")
"$uninstall" --keep-keys > result.log 2>&1
[[ -L $unit && -e $XDG_RUNTIME_DIR/pods.sock ]]
[[ $(grep -c '^systemctl ' "$TEST_COMMANDS") == "$before" ]]
grep -Fq "leaving linked unit $unit alone" result.log
# A purge would delete the pairing data the other tool's daemon still uses.
mkdir -p -- "$XDG_STATE_HOME/pods"
printf 'keys\n' > "$XDG_STATE_HOME/pods/keys.json"
home_before=$(home_snapshot)
commands_before=$(wc -l < "$TEST_COMMANDS")
expect_error "refusing to purge Pods data while another tool manages podsd.service at $unit" "$uninstall" --purge
[[ $(home_snapshot) == "$home_before" && $(wc -l < "$TEST_COMMANDS") == "$commands_before" ]]
remove_fixture_tree "$XDG_STATE_HOME/pods"
remove_fixture_file "$unit"
remove_fixture_file "$XDG_RUNTIME_DIR/pods.sock"

printf '%s\n' 'Testing that uninstall stops its own daemon beside a linked lower priority unit'
"$install" --binary "$fixture/pods-good"
mkdir -p -- "${shadow%/*}"
ln -s -- "$fixture/separately-managed.service" "$shadow"
home_before=$(home_snapshot)
commands_before=$(wc -l < "$TEST_COMMANDS")
# An install would delete the other tool's lower priority unit link.
expect_error "another tool manages podsd.service at $shadow" env PODS_SKIP_PACKAGES=0 "$install" --binary "$fixture/pods-good"
[[ $(home_snapshot) == "$home_before" && -L $shadow && $(wc -l < "$TEST_COMMANDS") == "$commands_before" ]]
expect_error "refusing to purge Pods data while another tool manages podsd.service at $shadow" "$uninstall" --purge
[[ $(home_snapshot) == "$home_before" && $(wc -l < "$TEST_COMMANDS") == "$commands_before" ]]
touch "$XDG_RUNTIME_DIR/pods.sock"
run_start=$(wc -l < "$TEST_COMMANDS")
"$uninstall" > result.log 2>&1
run_commands=$(tail -n "+$((run_start + 1))" "$TEST_COMMANDS")
grep -Fqx 'systemctl --user disable --now podsd.service' <<< "$run_commands"
grep -Fq "leaving linked unit $shadow alone" result.log
[[ ! -e $unit && ! -e $XDG_RUNTIME_DIR/pods.sock && ! -f $XDG_RUNTIME_DIR/podsd.service.enabled ]]
[[ -L $shadow && -f $fixture/separately-managed.service ]]
remove_fixture_file "$shadow"

printf '%s\n' 'Testing that uninstall leaves a daemon from a higher priority unit running'
foreign="$XDG_RUNTIME_DIR/systemd/user/podsd.service"
mkdir -p -- "${foreign%/*}" "${shadow%/*}"
printf '[Service]\nExecStart=/usr/bin/true\n' > "$foreign"
cp -- "$root/packaging/systemd/podsd.service" "$shadow"
touch "$XDG_RUNTIME_DIR/podsd.service.enabled" "$XDG_RUNTIME_DIR/podsd.service.active" "$XDG_RUNTIME_DIR/pods.sock"
# A purge would delete the pairing data under the daemon that keeps running.
mkdir -p -- "$XDG_STATE_HOME/pods"
printf 'keys\n' > "$XDG_STATE_HOME/pods/keys.json"
run_start=$(wc -l < "$TEST_COMMANDS")
expect_error "refusing to purge Pods data while podsd.service runs from $foreign, which is not the unit the installer writes" "$uninstall" --purge
run_commands=$(tail -n "+$((run_start + 1))" "$TEST_COMMANDS")
if grep -Eq '^systemctl --user (disable|stop) ' <<< "$run_commands"; then exit 1; fi
[[ -f $XDG_STATE_HOME/pods/keys.json && -f $shadow && -f $foreign && -f $XDG_RUNTIME_DIR/podsd.service.active ]]
remove_fixture_tree "$XDG_STATE_HOME/pods"
run_start=$(wc -l < "$TEST_COMMANDS")
"$uninstall"
run_commands=$(tail -n "+$((run_start + 1))" "$TEST_COMMANDS")
if grep -Eq '^systemctl --user (disable|stop) ' <<< "$run_commands"; then exit 1; fi
[[ ! -e $shadow && -f $foreign && -e $XDG_RUNTIME_DIR/pods.sock ]]
[[ -f $XDG_RUNTIME_DIR/podsd.service.enabled && -f $XDG_RUNTIME_DIR/podsd.service.active ]]
for path in "$foreign" "$XDG_RUNTIME_DIR"/{podsd.service.enabled,podsd.service.active,pods.sock}; do
    remove_fixture_file "$path"
done

printf '%s\n' 'Testing that purge stops for a running unit the installer did not write'
# A plain unit at the installer's own path that runs another program is still not the installer's.
mkdir -p -- "${unit%/*}" "$XDG_STATE_HOME/pods"
printf '[Service]\nExecStart=/usr/bin/true\n' > "$unit"
printf 'keys\n' > "$XDG_STATE_HOME/pods/keys.json"
touch "$XDG_RUNTIME_DIR/podsd.service.enabled" "$XDG_RUNTIME_DIR/podsd.service.active"
home_before=$(home_snapshot)
run_start=$(wc -l < "$TEST_COMMANDS")
expect_error "refusing to purge Pods data while podsd.service runs from $unit, which is not the unit the installer writes" "$uninstall" --purge
run_commands=$(tail -n "+$((run_start + 1))" "$TEST_COMMANDS")
if grep -Eq '^systemctl --user (disable|stop) ' <<< "$run_commands"; then exit 1; fi
[[ $(home_snapshot) == "$home_before" && -f $XDG_RUNTIME_DIR/podsd.service.active ]]
for path in "$unit" "$XDG_RUNTIME_DIR"/{podsd.service.enabled,podsd.service.active}; do
    remove_fixture_file "$path"
done
# The installer's own unit, running, still purges.
"$install" --binary "$fixture/pods-good"
[[ -f $XDG_RUNTIME_DIR/podsd.service.active ]]
"$uninstall" --purge
[[ ! -e $XDG_STATE_HOME/pods && ! -e $unit && ! -f $XDG_RUNTIME_DIR/podsd.service.active ]]

printf '%s\n' 'Testing that uninstall leaves a plain unit the installer did not write'
foreign_unit=$'[Service]\nExecStart=/usr/bin/pods daemon'
"$install" --binary "$fixture/pods-good"
printf '%s\n' "$foreign_unit" > "$unit"
touch "$XDG_RUNTIME_DIR/pods.sock"
run_start=$(wc -l < "$TEST_COMMANDS")
"$uninstall" > result.log 2>&1
run_commands=$(tail -n "+$((run_start + 1))" "$TEST_COMMANDS")
if grep -Eq '^systemctl --user (disable|stop) ' <<< "$run_commands"; then exit 1; fi
[[ -f $unit && ! -L $unit ]]
printf '%s\n' "$foreign_unit" | cmp -- - "$unit"
[[ -f $XDG_RUNTIME_DIR/podsd.service.enabled && -f $XDG_RUNTIME_DIR/podsd.service.active && -e $XDG_RUNTIME_DIR/pods.sock ]]
[[ ! -e $app ]]
grep -Fq "leaving $unit alone, as the installer did not write it" result.log
remove_fixture_file "$unit"
# A foreign unit at the primary path hides the installer's shadow copy, so only the shadow goes.
"$install" --binary "$fixture/pods-good"
mkdir -p -- "${shadow%/*}"
cp -- "$root/packaging/systemd/podsd.service" "$shadow"
printf '%s\n' "$foreign_unit" > "$unit"
run_start=$(wc -l < "$TEST_COMMANDS")
"$uninstall" > result.log 2>&1
run_commands=$(tail -n "+$((run_start + 1))" "$TEST_COMMANDS")
if grep -Eq '^systemctl --user (disable|stop) ' <<< "$run_commands"; then exit 1; fi
[[ ! -e $shadow && -f $unit && ! -L $unit ]]
printf '%s\n' "$foreign_unit" | cmp -- - "$unit"
[[ -f $XDG_RUNTIME_DIR/podsd.service.enabled && -f $XDG_RUNTIME_DIR/podsd.service.active && -e $XDG_RUNTIME_DIR/pods.sock ]]
grep -Fq "leaving $unit alone, as the installer did not write it" result.log
# A stopped custom daemon lets --purge clear the data while leaving the foreign unit in place.
remove_fixture_file "$XDG_RUNTIME_DIR/podsd.service.active"
mkdir -p -- "$XDG_STATE_HOME/pods"
printf 'keys\n' > "$XDG_STATE_HOME/pods/keys.json"
run_start=$(wc -l < "$TEST_COMMANDS")
"$uninstall" --purge > result.log 2>&1
run_commands=$(tail -n "+$((run_start + 1))" "$TEST_COMMANDS")
if grep -Eq '^systemctl --user (disable|stop) ' <<< "$run_commands"; then exit 1; fi
[[ -f $unit && ! -L $unit && ! -e $XDG_STATE_HOME/pods ]]
printf '%s\n' "$foreign_unit" | cmp -- - "$unit"
grep -Fq "leaving $unit alone, as the installer did not write it" result.log
for path in "$unit" "$XDG_RUNTIME_DIR"/{podsd.service.enabled,pods.sock}; do
    remove_fixture_file "$path"
done

printf '%s\n' 'Testing that install refuses a plain unit the installer did not write'
mkdir -p -- "${unit%/*}" "${shadow%/*}"
printf '%s\n' "$foreign_unit" > "$unit"
home_before=$(home_snapshot)
commands_before=$(wc -l < "$TEST_COMMANDS")
expect_error "podsd.service at $unit is not the unit the installer writes. Move it aside before installing" \
    env PODS_SKIP_PACKAGES=0 "$install" --binary "$fixture/pods-good"
[[ $(home_snapshot) == "$home_before" && $(wc -l < "$TEST_COMMANDS") == "$commands_before" ]]
remove_fixture_file "$unit"
printf '%s\n' "$foreign_unit" > "$shadow"
home_before=$(home_snapshot)
commands_before=$(wc -l < "$TEST_COMMANDS")
expect_error "podsd.service at $shadow is not the unit the installer writes. Move it aside before installing" \
    env PODS_SKIP_PACKAGES=0 "$install" --binary "$fixture/pods-good"
[[ $(home_snapshot) == "$home_before" && $(wc -l < "$TEST_COMMANDS") == "$commands_before" ]]
remove_fixture_file "$shadow"

printf '%s\n' 'Testing that uninstall removes the socket only after it stopped its own daemon'
PODS_SKIP_SERVICE=1 "$install" --binary "$fixture/pods-good"
touch "$XDG_RUNTIME_DIR/pods.sock"
PODS_SKIP_SERVICE=1 "$uninstall"
[[ ! -e $unit && -e $XDG_RUNTIME_DIR/pods.sock ]]
# Our own unit with no running daemon is disabled, and the socket it never held stays.
"$install" --binary "$fixture/pods-good"
remove_fixture_file "$XDG_RUNTIME_DIR/podsd.service.active"
run_start=$(wc -l < "$TEST_COMMANDS")
"$uninstall"
run_commands=$(tail -n "+$((run_start + 1))" "$TEST_COMMANDS")
grep -Fqx 'systemctl --user disable --now podsd.service' <<< "$run_commands"
[[ ! -e $unit && ! -f $XDG_RUNTIME_DIR/podsd.service.enabled && -e $XDG_RUNTIME_DIR/pods.sock ]]
remove_fixture_file "$XDG_RUNTIME_DIR/pods.sock"

printf '%s\n' 'Testing that uninstall removes the units setup-user moved aside'
"$install" --binary "$fixture/pods-good"
retired='before-package.1764500000123456789'
mkdir -p -- "${shadow%/*}" "${default_shadow%/*}"
cp -- "$root/packaging/systemd/podsd.service" "$unit.$retired"
cp -- "$root/packaging/systemd/podsd.service" "$default_shadow.$retired"
# setup-user writes none of these: a nearby name, an edited unit and a link.
cp -- "$root/packaging/systemd/podsd.service" "$unit.$retired.bak"
cp -- "$root/packaging/systemd/podsd.service" "$unit.before-package."
printf '[Service]\nExecStart=/opt/pods/pods daemon\n' > "$shadow.$retired"
ln -s -- "$unit.$retired.bak" "$default_shadow.before-package.1764500000123456790"
"$uninstall"
[[ ! -e $unit && ! -e $unit.$retired && ! -e $default_shadow.$retired ]]
[[ -f $unit.$retired.bak && -f $unit.before-package. && -f $shadow.$retired ]]
[[ -L $default_shadow.before-package.1764500000123456790 ]]
for path in "$unit".before-package.* "$shadow.$retired" "$default_shadow".before-package.*; do
    remove_fixture_file "$path"
done

printf '%s\n' 'Testing that a failed install puts the legacy widget back'
real_mv=$(command -v mv)
mkdir -- fail-mv
cat > fail-mv/mv <<STUB
#!/bin/sh
# Fails the one move whose destination matches PODS_TEST_FAIL_MV and runs every other move.
for destination; do :; done
case \$destination in \$PODS_TEST_FAIL_MV) exit 1 ;; esac
exec $real_mv "\$@"
STUB
chmod 0755 -- fail-mv/mv
legacy_widget="$plugin/io.github.thisisgm.omapods"
"$install" --binary "$fixture/pods-good"
mkdir -- "$legacy_widget"
printf 'legacy plugin\n' > "$legacy_widget/manifest.json"
# An upgrade whose previous link cannot be published fails before the legacy widget is touched.
run_start=$(wc -l < "$TEST_COMMANDS")
expect_error "rolling back $upgrade" env PATH="$fixture/fail-mv:$PATH" PODS_TEST_FAIL_MV="$app/previous" "$good/install.sh"
run_commands=$(tail -n "+$((run_start + 1))" "$TEST_COMMANDS")
[[ $(readlink -- "$app/current") == "$version" && ! -e $app/$upgrade && ! -L $app/previous ]]
grep -Fqx 'legacy plugin' "$legacy_widget/manifest.json"
if grep -Fq 'omarchy plugin disable io.github.thisisgm.omapods' <<< "$run_commands"; then exit 1; fi
# A legacy widget that was disabled but could not be moved aside.
run_start=$(wc -l < "$TEST_COMMANDS")
expect_error "rolling back $version" env PATH="$fixture/fail-mv:$PATH" \
    PODS_TEST_FAIL_MV="$HOME/.config/omarchy/pods-legacy.*/io.github.thisisgm.omapods" "$install" --binary "$fixture/pods-good"
run_commands=$(tail -n "+$((run_start + 1))" "$TEST_COMMANDS")
[[ $(readlink -- "$app/current") == "$version" ]]
grep -Fqx 'legacy plugin' "$legacy_widget/manifest.json"
grep -Fqx 'omarchy plugin disable io.github.thisisgm.omapods' <<< "$run_commands"
grep -Fqx 'omarchy plugin enable io.github.thisisgm.omapods' <<< "$run_commands"
grep -Fq 'legacy widget io.github.thisisgm.omapods is back at its default place in the bar' result.log
"$uninstall"
remove_fixture_tree "$legacy_widget"

printf '%s\n' 'Testing that an interrupt during the widget wait puts the legacy widget back'
cp -- stubs/omarchy stubs/omarchy.orig
cat > stubs/omarchy <<'STUB'
#!/bin/sh
printf 'omarchy %s\n' "$*" >> "$TEST_COMMANDS"
# Holds one step until the test releases it, as a slow shell would, then answers as the step names.
hold() {
    touch "$XDG_RUNTIME_DIR/held-$1"
    tries=0
    until [ -f "$XDG_RUNTIME_DIR/release-$1" ]; do
        tries=$((tries + 1))
        [ "$tries" -le 100 ] || exit 2
        sleep 0.1
    done
}
case "$1 $2 $3" in
    'plugin enable superwhisper.pods') hold wait; exit 1 ;;
    'plugin disable superwhisper.pods') hold rollback ;;
    'plugin disable io.github.thisisgm.omapods') hold legacy ;;
esac
STUB
chmod 0755 -- stubs/omarchy
# Prints nothing and fails when the stub never reaches the named step.
wait_for_step() {
    local tries
    for ((tries = 0; tries < 100; tries++)); do
        if [[ -f $XDG_RUNTIME_DIR/held-$1 ]]; then return 0; fi
        sleep 0.1
    done
    return 1
}
# The first install of this suite saved its legacy widget in a pods-legacy folder that stays.
saved_widgets=$(compgen -G "$HOME/.config/omarchy/pods-legacy.*")
# An interrupt while the legacy widget is being disabled enables it again and claims no move.
mkdir -- "$legacy_widget"
printf 'legacy plugin\n' > "$legacy_widget/manifest.json"
run_start=$(wc -l < "$TEST_COMMANDS")
"$install" --binary "$fixture/pods-good" > result.log 2>&1 &
installer=$!
wait_for_step legacy
kill -TERM "$installer"
touch "$XDG_RUNTIME_DIR/release-legacy"
interrupt_status=0
wait "$installer" || interrupt_status=$?
[[ $interrupt_status == 143 ]]
run_commands=$(tail -n "+$((run_start + 1))" "$TEST_COMMANDS")
grep -Fqx 'omarchy plugin enable io.github.thisisgm.omapods' <<< "$run_commands"
if grep -Fq 'is back at its default place' result.log; then exit 1; fi
grep -Fqx 'legacy plugin' "$legacy_widget/manifest.json"
[[ $(compgen -G "$HOME/.config/omarchy/pods-legacy.*") == "$saved_widgets" ]]
[[ ! -e $app/current && ! -e $plugin/superwhisper.pods && ! -e $unit && ! -L $HOME/.local/bin/pods ]]
remove_fixture_tree "$legacy_widget"
# The legacy step stays released, so the runs below pass it at once.
for interrupts in 1 2; do
    mkdir -- "$legacy_widget"
    printf 'legacy plugin\n' > "$legacy_widget/manifest.json"
    "$install" --binary "$fixture/pods-good" > result.log 2>&1 &
    installer=$!
    wait_for_step wait
    kill -TERM "$installer"
    touch "$XDG_RUNTIME_DIR/release-wait"
    wait_for_step rollback
    # The second run also interrupts the rollback while it disables the new widget.
    if ((interrupts == 2)); then kill -TERM "$installer"; fi
    touch "$XDG_RUNTIME_DIR/release-rollback"
    interrupt_status=0
    wait "$installer" || interrupt_status=$?
    [[ $interrupt_status == 143 ]]
    grep -Fqx 'legacy plugin' "$legacy_widget/manifest.json"
    [[ $(compgen -G "$HOME/.config/omarchy/pods-legacy.*") == "$saved_widgets" ]]
    [[ ! -e $app/current && ! -e $plugin/superwhisper.pods && ! -e $unit && ! -L $HOME/.local/bin/pods ]]
    for step in wait rollback; do
        remove_fixture_file "$XDG_RUNTIME_DIR/held-$step"
        remove_fixture_file "$XDG_RUNTIME_DIR/release-$step"
    done
    remove_fixture_tree "$legacy_widget"
done
remove_fixture_file "$XDG_RUNTIME_DIR/held-legacy"
remove_fixture_file "$XDG_RUNTIME_DIR/release-legacy"
mv -f -- stubs/omarchy.orig stubs/omarchy

# A parent may start the installer with SIGPIPE ignored, which Bash then cannot trap, so each case runs both ways.
for disposition in default ignore; do
    printf 'Testing that a failure rolls back after the reader of its messages goes away, SIGPIPE %s\n' "$disposition"
    "$install" --binary "$fixture/pods-good"
    cp -- stubs/omarchy-shell stubs/omarchy-shell.orig
    cat > stubs/omarchy-shell <<'STUB'
#!/bin/sh
printf 'omarchy-shell %s\n' "$*" >> "$TEST_COMMANDS"
printf 'omarchy-shell: no shell is running\n' >&2
# Fails once the stderr reader has gone, so the installer's own failure message meets a closed pipe.
tries=0
until [ -f "$XDG_RUNTIME_DIR/reader-gone" ]; do
    tries=$((tries + 1))
    [ "$tries" -le 100 ] || exit 2
    sleep 0.1
done
exit 1
STUB
    chmod 0755 -- stubs/omarchy-shell
    failure_status=0
    # Only a reader that saw the shell's error closes its end of the pipe and says so.
    env "--$disposition-signal=PIPE" "$good/install.sh" > result.log 2> >(grep -m 1 -q 'no shell is running' && exec 0<&- && touch "$XDG_RUNTIME_DIR/reader-gone") ||
        failure_status=$?
    mv -f -- stubs/omarchy-shell.orig stubs/omarchy-shell
    [[ $(readlink -- "$app/current") == "$version" && ! -e $app/$upgrade && ! -L $app/previous ]]
    [[ $(readlink -- "$HOME/.local/bin/pods") == "$app/current/bin/pods" && -f $unit ]]
    # The failure came before the daemon step, so the old daemon was never stopped.
    [[ -f $XDG_RUNTIME_DIR/podsd.service.active ]]
    # Bash runs the EXIT trap when SIGPIPE ends it and then reports the signal.
    expected_status=141
    # With SIGPIPE ignored the write fails instead, errexit starts the cleanup and the status is 1.
    if [[ $disposition == ignore ]]; then expected_status=1; fi
    [[ $failure_status == "$expected_status" && -f $XDG_RUNTIME_DIR/reader-gone ]]
    remove_fixture_file "$XDG_RUNTIME_DIR/reader-gone"
    "$uninstall"

    printf 'Testing that a rollback finishes after the reader of its messages goes away, SIGPIPE %s\n' "$disposition"
    "$install" --binary "$fixture/pods-good"
    # The upgrade then links the widget itself, so its rollback disables the widget and reports a failure to.
    remove_fixture_file "$plugin/superwhisper.pods"
    cp -- stubs/omarchy stubs/omarchy.orig
    cat > stubs/omarchy <<'STUB'
#!/bin/sh
printf 'omarchy %s\n' "$*" >> "$TEST_COMMANDS"
if [ "$1 $2 $3" = 'plugin disable superwhisper.pods' ]; then
    # Fails once the stderr reader has gone, so the rollback's next message meets a closed pipe.
    tries=0
    until [ -f "$XDG_RUNTIME_DIR/reader-gone" ]; do
        tries=$((tries + 1))
        [ "$tries" -le 100 ] || exit 2
        sleep 0.1
    done
    exit 1
fi
STUB
    chmod 0755 -- stubs/omarchy
    rollback_status=0
    # Only a reader that saw the rollback's first line closes its end of the pipe and says so.
    env "--$disposition-signal=PIPE" "$failed/install.sh" > result.log 2> >(grep -m 1 -q "rolling back $upgrade" && exec 0<&- && touch "$XDG_RUNTIME_DIR/reader-gone") ||
        rollback_status=$?
    mv -f -- stubs/omarchy.orig stubs/omarchy
    [[ $(readlink -- "$app/current") == "$version" && ! -e $app/$upgrade && ! -e $plugin/superwhisper.pods ]]
    # The old daemon was running, so the rollback's last step restarted it on the old version.
    [[ $(tail -n 1 "$TEST_COMMANDS") == "$version" && -f $XDG_RUNTIME_DIR/podsd.service.active ]]
    [[ $rollback_status == 1 && -f $XDG_RUNTIME_DIR/reader-gone ]]
    remove_fixture_file "$XDG_RUNTIME_DIR/reader-gone"
    "$uninstall"

    printf 'Testing that a second interrupt does not end a restore step of the rollback, SIGPIPE %s\n' "$disposition"
    "$install" --binary "$fixture/pods-good"
    cp -- stubs/systemctl stubs/systemctl.orig
    cat > stubs/systemctl <<STUB
#!/bin/sh
# The rollback's restart of the old daemon gets TERM, standing in for the INT a second Ctrl-C sends to the whole group.
if [ "\$*" = '--user restart podsd.service' ] && [ "\$(readlink "\$XDG_DATA_HOME/pods/app/current")" = $version ]; then
    kill -TERM \$\$
    touch "\$XDG_RUNTIME_DIR/restart-survived"
fi
exec "$fixture/stubs/systemctl.orig" "\$@"
STUB
    chmod 0755 -- stubs/systemctl
    rollback_status=0
    env "--$disposition-signal=PIPE" "$failed/install.sh" > result.log 2>&1 || rollback_status=$?
    mv -f -- stubs/systemctl.orig stubs/systemctl
    grep -Fq 'failed health check' result.log
    [[ $rollback_status == 1 && -f $XDG_RUNTIME_DIR/restart-survived ]]
    # The restart ran to its end, so the old daemon is running again on the old version.
    [[ $(tail -n 1 "$TEST_COMMANDS") == "$version" && -f $XDG_RUNTIME_DIR/podsd.service.active ]]
    [[ $(readlink -- "$app/current") == "$version" && ! -e $app/$upgrade ]]
    remove_fixture_file "$XDG_RUNTIME_DIR/restart-survived"
    "$uninstall"
done

printf '%s\n' 'Testing the BlueZ hint when BlueZ does not answer'
cp -- stubs/busctl stubs/busctl.orig
printf '#!/bin/sh\nexit 1\n' > stubs/busctl
chmod 0755 -- stubs/busctl
"$install" --binary "$fixture/pods-good" > result.log 2>&1
mv -f -- stubs/busctl.orig stubs/busctl
if grep -Fq 'BlueZ experimental monitoring is off' result.log; then exit 1; fi
grep -Fq 'Pods could not ask BlueZ about hci0' result.log
grep -Fq 'run omarchy pkg add pods or rerun the unpinned web installer' result.log
"$uninstall"

printf '%s\n' 'Testing that the librepods binary goes only when its unit runs it from the home'
legacy_unit="$XDG_CONFIG_HOME/systemd/user/librepods.service"
mkdir -p -- "${legacy_unit%/*}"
printf '[Service]\n#ExecStart=%%h/.local/bin/librepods daemon\nExecStart=/usr/bin/librepods\n' > "$legacy_unit"
printf 'other binary\n' > "$HOME/.local/bin/librepods"
"$install" --binary "$fixture/pods-good"
[[ ! -e $legacy_unit && $(< "$HOME/.local/bin/librepods") == 'other binary' ]]
"$uninstall"
remove_fixture_file "$HOME/.local/bin/librepods"
# A local bin folder linked out of the home holds nothing the installer may delete.
mv -T -- "$HOME/.local/bin" "$fixture/bin-aside"
mkdir -- "$fixture/outside-bin"
ln -s -- "$fixture/outside-bin" "$HOME/.local/bin"
printf '[Service]\nExecStart=%%h/.local/bin/librepods daemon\n' > "$legacy_unit"
printf 'old binary\n' > "$fixture/outside-bin/librepods"
ln -s -- librepods "$fixture/outside-bin/librepods-ctl"
"$install" --binary "$fixture/pods-good"
[[ ! -e $legacy_unit && $(< "$fixture/outside-bin/librepods") == 'old binary' ]]
[[ $(readlink -- "$fixture/outside-bin/librepods-ctl") == librepods ]]
"$uninstall"
remove_fixture_file "$fixture/outside-bin/librepods-ctl"
remove_fixture_file "$HOME/.local/bin"
mv -T -- "$fixture/bin-aside" "$HOME/.local/bin"

printf '%s\n' 'Testing that only Omarchy hears about the Omarchy package'
# An omarchy on the host must not answer here, so this run sees every host program except omarchy.
mkdir -- no-omarchy
IFS=: read -ra host_dirs <<< "${PATH#"$fixture/stubs:"}"
for dir in "${host_dirs[@]}"; do
    [[ $dir == /?* ]] || continue
    for program in "$dir"/*; do
        program_name=${program##*/}
        if [[ $program_name != omarchy && -f $program && -x $program && ! -e no-omarchy/$program_name ]]; then
            ln -s -- "$program" "no-omarchy/$program_name"
        fi
    done
done
mv -- stubs/omarchy stubs/omarchy.off
PATH="$fixture/stubs:$fixture/no-omarchy" "$install" --binary "$fixture/pods-good" > result.log 2>&1
mv -- stubs/omarchy.off stubs/omarchy
if grep -Fq 'omarchy pkg add pods' result.log; then exit 1; fi
"$uninstall"

printf '%s\n' 'Testing dependency command selection'
mkdir -p -- managers
export PODS_SKIP_PACKAGES=0
ln -s -- "$(command -v bash)" managers/bash
ln -s -- "$(command -v id)" managers/id
cat > managers/sudo <<'STUB'
#!/bin/sh
printf '%s\n' "sudo $*" >> "$TEST_COMMANDS"
STUB
cat > managers/pacman <<'STUB'
#!/bin/sh
exit 1
STUB
cp -- managers/pacman managers/rpm
cp -- managers/pacman managers/dpkg-query
cp -- managers/pacman managers/apt-get
cp -- managers/pacman managers/dnf
cp -- managers/pacman managers/zypper
chmod 0755 -- managers/{sudo,pacman,rpm,dpkg-query,apt-get,dnf,zypper}
deps="$root/packaging/dependencies.sh"
PATH="$fixture/managers" "$deps" install
grep -Fqx 'sudo pacman -S --needed --noconfirm pipewire pipewire-pulse bluez' "$TEST_COMMANDS"
cp -- stubs/omarchy managers/omarchy
PATH="$fixture/managers" "$deps" install
grep -Fqx 'omarchy pkg add pipewire pipewire-pulse bluez' "$TEST_COMMANDS"
rm -- managers/{omarchy,pacman}
PATH="$fixture/managers" "$deps" install
grep -Fqx 'sudo apt-get install -y pipewire pipewire-pulse bluez' "$TEST_COMMANDS"
rm -- managers/apt-get
PATH="$fixture/managers" "$deps" install
grep -Fqx 'sudo dnf install -y pipewire pipewire-pulseaudio bluez' "$TEST_COMMANDS"
rm -- managers/dnf
PATH="$fixture/managers" "$deps" install
grep -Fqx 'sudo zypper --non-interactive install pipewire pipewire-pulseaudio bluez' "$TEST_COMMANDS"
mkdir -p -- no-managers
ln -s -- "$(command -v bash)" no-managers/bash
ln -s -- "$(command -v id)" no-managers/id
# A glibc distro with none of the four managers needs a way past the package step.
expect_error 'PODS_SKIP_PACKAGES=1' env PATH="$fixture/no-managers" "$deps" install
printf '%s\n' 'Packaging tests passed'
