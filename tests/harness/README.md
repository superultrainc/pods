# Service harness

`shell.qml` is a Quickshell configuration that runs the plugin's real
`Service.qml` in the real Quickshell, against a state directory the run made,
and prints one line for every change of `daemonReachable`, `connected`,
`lastError`, `actionStatus`, `schemaUnsupported`, `noiseMode`,
`conversationalAwareness` and `oneBudANC`:

```
harness {"daemonReachable":true,"connected":false,"lastError":"","actionStatus":"","schemaUnsupported":false,"noiseMode":-1,"conversationalAwareness":false,"oneBudANC":false}
```

The first line is the state before the first read. Quickshell prefixes each
line with its log level, so match on `harness {`.

Quickshell resolves imports only inside its config folder, and the stock
plugin validator refuses a plugin folder that holds a symlink, so each run
copies `shell.qml`, `Service.qml` and `Model.js` into a folder of its own and
runs Quickshell on that folder.

| Variable | Meaning |
|---|---|
| `XDG_STATE_HOME` | Required, absolute. The harness refuses to start when it is unset or relative. |
| `PODS_HARNESS_SECONDS` | How long the harness runs before it ends itself. Default 10. |
| `PODS_HARNESS_CHANGE` | One change, or several separated by commas: `noise` and a mode as `pods set` takes them, `ca on` or `ca off`, `onebud on` or `onebud off`, such as `noise anc,ca on`. One second after start the harness calls the service's setter for each, all in the same tick, and prints a line such as `harness sent noise anc` for each. Refused unless `XDG_RUNTIME_DIR` and `XDG_STATE_HOME` have the same parent directory, because with the session's own runtime directory and a client on `PATH` the change would reach real AirPods. |

Exit status 0 is a run that ended on its timer, 2 is a refusal, and its
reason is printed as `harness refused: ...`.

These checks compare path strings only. They do not prove that the run made
the directories, and an absolute `XDG_STATE_HOME` can still name the real
state directory. The setup below puts `HOME` and the XDG state, config, cache,
data and runtime directories inside a fresh `mktemp -d`.

## Requirements

A desktop session: Quickshell needs a display even though the harness draws
nothing. Run it from the repository root, in a terminal of that session. The
sandbox gives the run a runtime directory of its own and names the session's
display by its full path, so Quickshell's run record stays inside the run and
a client started by `Service.qml` cannot find a running daemon's socket.

## Setup, shared by every arm

The setup needs Bash, Quickshell and a running Wayland session. Every arm
runs in a directory of its own. Nothing outside it is written.

```bash
run=$(mktemp -d)
mkdir -p "$run/state/pods" "$run/home" "$run/config"
mkdir -m 700 "$run/runtime"
cp tests/harness/shell.qml Service.qml Model.js "$run/config/"
state="$run/state/pods/status.json"
# An absolute WAYLAND_DISPLAY is kept as it is; a bare socket name is in the session's runtime directory.
case "$WAYLAND_DISPLAY" in
  /*) display="$WAYLAND_DISPLAY" ;;
  *) display="$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ;;
esac
sandbox=(env HOME="$run/home" XDG_STATE_HOME="$run/state"
  XDG_CONFIG_HOME="$run/home/.config" XDG_CACHE_HOME="$run/home/.cache"
  XDG_DATA_HOME="$run/home/.local/share"
  XDG_RUNTIME_DIR="$run/runtime" WAYLAND_DISPLAY="$display")
away='{"connected":false,"noise_mode":-1,"schema_version":1}'
near='{"connected":true,"noise_mode":2,"schema_version":1,"supports_noise_control":true}'
# The same with advert_intake, the key only the Rust daemon writes.
current='{"advert_intake":"paused","connected":true,"noise_mode":2,"schema_version":1,"supports_noise_control":true}'
# Stubs that record their arguments, one run per line, in $run/<name>.log, and exit 0; each arm removes the logs before every run.
mkdir "$run/bin"
for name in pods pods-ctl; do
  printf '#!/bin/sh\necho "$*" >> "%s/%s.log"\n' "$run" "$name" > "$run/bin/$name"
  chmod +x "$run/bin/$name"
done
# Replaces the file whole, as both daemons do.
publish() { printf '%s\n' "$1" > "$state.new" && mv -f "$state.new" "$state"; }
# Waits until the output holds at least $2 lines holding $1, for at most 50 tries of 0.2 s.
await() {
  local tries=50
  until [ "$(grep -c -F -- "$1" "$run/out")" -ge "$2" ]; do
    tries=$((tries - 1))
    [ "$tries" -gt 0 ] || { echo "no line holding $1 after 10 s" >&2; return 1; }
    sleep 0.2
  done
}
```

A negative control runs the released `Service.qml` of 1.3.6, the last release
of the earlier Omarchy plugin, before Pods restarted its version numbers at 1.0.
This repository's history does not hold that release, so this arm is only for
someone who already has its `Service.qml` and `Model.js`. Copy them from a
machine that still runs 1.3.6 into a directory of your own and point `old` at
it:

```bash
old=/path/to/1.3.6 # holds Service.qml and Model.js
mkdir -p "$run/old"
cp "$old/Service.qml" "$old/Model.js" tests/harness/shell.qml "$run/old/"
ln -s pods "$run/state/librepods" # the state directory 1.3.6 reads
ln -s pods-ctl "$run/bin/librepods-ctl" # the client 1.3.6 runs
```

and `-p "$run/old"` in place of `-p "$run/config"` below. The two links give
1.3.6 its own names for the sandbox state directory and the client stub.

When the arm is done:

```bash
case "$run" in /tmp/*) rm -r -- "$run" ;; esac
```

## an_oversized_file_is_refused_and_the_shell_does_not_grow

```bash
publish "$away"
"${sandbox[@]}" PODS_HARNESS_SECONDS=20 qs --no-color -p "$run/config" > "$run/out" 2>&1 &
pid=$!
await '"daemonReachable":true' 1
grep VmRSS "/proc/$pid/status"
head -c 67108864 /dev/zero | tr '\0' x > "$state.new" && mv -f "$state.new" "$state"
await 'status file' 1
grep VmRSS "/proc/$pid/status"
wait "$pid"
```

Passes when the last `harness` line carries
`"lastError":"The pods status file is too large to read"` and the second
`VmRSS` is within a few MiB of the first, far under the 64 MiB file. The
released `Service.qml` reads the whole file instead: its second `VmRSS` is
larger by at least the file's size, and its `lastError` starts
`Could not read the`.

Run it a second time with the 64 MiB file in place before the harness starts
and compare its `VmRSS` after the first line against a start with `$away`, so
the first read is covered as well as a change.

## a_document_of_the_old_daemon_reads_as_before

With a 1.3.6 daemon running, copy its document into the sandbox:

```bash
cp "${XDG_STATE_HOME:-$HOME/.local/state}/librepods/status.json" "$state" # legacy install
"${sandbox[@]}" PODS_HARNESS_SECONDS=3 qs --no-color -p "$run/config" > "$run/out" 2>&1
grep -F 'harness {' "$run/out" | tail -n 1
```

Passes when that line reads `"daemonReachable":true`, `"lastError":""`, and
`connected` equal to the document's own `connected`, and when the released
`Service.qml` prints the same line for the same copy.

## a_file_replaced_by_rename_is_read_again

```bash
publish "$away"
"${sandbox[@]}" PODS_HARNESS_SECONDS=20 qs --no-color -p "$run/config" > "$run/out" 2>&1 &
pid=$!
await '"daemonReachable":true' 1
publish "$near";  await '"connected":true' 1
publish "$away";  await '"connected":false' 3
rm -- "$state";   await '"daemonReachable":false' 2
publish "$away";  await '"daemonReachable":true' 4
wait "$pid"
grep -F 'harness {' "$run/out"
```

Passes when every `await` returns 0 and the lines read, in order: not
reachable (before the first read), reachable and not connected, connected,
not connected, not reachable (the file is gone, as when the daemon stops),
and reachable again (the daemon is back).

## a_state_home_made_after_the_shell_is_read

The first boot shape: neither the state home nor its `pods` directory
exists when the shell starts, and the daemon makes both at once.

```bash
rmdir -- "$run/state/pods" "$run/state"
"${sandbox[@]}" PODS_HARNESS_SECONDS=20 qs --no-color -p "$run/config" > "$run/out" 2>&1 &
pid=$!
await '"daemonReachable":false' 1
mkdir -p -- "$run/state/pods" && publish "$away"
await '"daemonReachable":true' 1
rm -- "$state" && rmdir -- "$run/state/pods"
await '"daemonReachable":false' 2
mkdir -- "$run/state/pods" && publish "$away"
await '"daemonReachable":true' 2
wait "$pid"
grep -F 'harness {' "$run/out"
```

Passes when every `await` returns 0 and the lines read, in order: not
reachable (nothing exists yet), reachable (the directories and the file
appeared together), not reachable (the file and its directory are gone), and
reachable again (both are back). No timer drives any of these reads, so a
watch that misses an event leaves its `await` failing after 10 s.

## A change with no pods-ctl on PATH

```bash
publish "$near"
"${sandbox[@]}" PATH=/usr/bin PODS_HARNESS_CHANGE="noise anc" PODS_HARNESS_SECONDS=8 \
  qs --no-color -p "$run/config" > "$run/out" 2>&1
grep -F -e 'harness' -e 'failed to start' "$run/out"
```

`PATH=/usr/bin` still holds `qs` and `head`, and not `pods-ctl`, which
`setup` installs under `~/.local/bin`. This arm records what the panel shows a
person whose client is missing; it is not a pass rule. The head and the
released `Service.qml` print the same: `harness sent noise anc`, then
Quickshell's
`WARN: Process failed to start, likely because the binary could not be found`,
and no further `harness {` line, because Quickshell emits no `exited` for a
process that failed to start, so `actionStatus` stays empty.

## a_current_daemon_gets_set

```bash
publish "$current"
rm -f -- "$run/pods.log" "$run/pods-ctl.log"
"${sandbox[@]}" PATH="$run/bin:/usr/bin" PODS_HARNESS_CHANGE="noise anc" PODS_HARNESS_SECONDS=3 \
  qs --no-color -p "$run/config" > "$run/out" 2>&1
grep -F 'harness sent' "$run/out"; cat "$run/pods.log"; ls "$run/pods-ctl.log"
```

Passes when `pods.log` holds the one line `set noise anc` and
`pods-ctl.log` does not exist. The released `Service.qml` sends `noise:anc`
through the linked `pods-ctl` stub for the same document, so its `pods.log`
does not exist and its `pods-ctl.log` holds `noise:anc`.

## an_old_daemon_gets_the_old_verb_and_never_set

With a 1.3.6 daemon running, copy its document into the sandbox:

```bash
cp "${XDG_STATE_HOME:-$HOME/.local/state}/librepods/status.json" "$state" # legacy install
rm -f -- "$run/pods.log" "$run/pods-ctl.log"
"${sandbox[@]}" PATH="$run/bin:/usr/bin" PODS_HARNESS_CHANGE="noise anc" PODS_HARNESS_SECONDS=3 \
  qs --no-color -p "$run/config" > "$run/out" 2>&1
grep -F 'harness sent' "$run/out"; cat "$run/pods-ctl.log"; ls "$run/pods.log"
```

Passes when `pods-ctl.log` holds the one line `noise:anc` and
`pods.log` does not exist, and when the released `Service.qml` leaves the
same two files for the same copy.

## a_refusal_reaches_action_status_and_clears_the_hold

The `pods` stub prints what `pods set` prints for a bad value and
exits 1:

```bash
cat > "$run/bin/pods" <<STUB
#!/bin/sh
echo "\$*" >> "$run/pods.log"
printf 'That setting does not take this value.\\nValues: off, anc, transparency, adaptive, cycle\\n' >&2
exit 1
STUB
publish "$current"
rm -f -- "$run/pods.log" "$run/pods-ctl.log"
"${sandbox[@]}" PATH="$run/bin:/usr/bin" PODS_HARNESS_CHANGE="noise anc" PODS_HARNESS_SECONDS=6 \
  qs --no-color -p "$run/config" > "$run/out" 2>&1
grep -F -e 'harness' -e 'Values' "$run/out"; cat "$run/pods.log"
```

Passes when `pods.log` holds `set noise anc`, no line of the output holds
`Values`, and the `harness {` lines after `harness sent noise anc` read, in
order: `"noiseMode":1` (the click, held), a line with
`"actionStatus":"That setting does not take this value."`, a line with that
`actionStatus` and `"noiseMode":2` (the hold dropped and the file read again),
then `"actionStatus":""`. The hold lasts 4 s and the status 2.2 s, so
`"noiseMode":2` before `"actionStatus":""` shows the refusal dropped the hold.
The released `Service.qml` sends `noise:anc` through the linked `pods-ctl`
stub instead, which takes it, so it shows no `actionStatus` at all.

## a_refusal_is_worded_by_the_program_that_ran

The `pods` stub replaces the document with one of the old daemon, sleeps for
one second to give the panel time to read it, then refuses:

```bash
cat > "$run/bin/pods" <<STUB
#!/bin/sh
echo "\$*" >> "$run/pods.log"
printf '%s\n' '$away' > "$state.new" && mv -f "$state.new" "$state"
sleep 1
printf 'That setting does not take this value.\\nValues: off, anc, transparency, adaptive, cycle\\n' >&2
exit 1
STUB
publish "$current"
rm -f -- "$run/pods.log" "$run/pods-ctl.log"
"${sandbox[@]}" PATH="$run/bin:/usr/bin" PODS_HARNESS_CHANGE="noise anc" PODS_HARNESS_SECONDS=6 \
  qs --no-color -p "$run/config" > "$run/out" 2>&1
grep -F -e 'harness' -e 'Values' "$run/out"; cat "$run/pods.log"
```

Passes when `pods.log` holds `set noise anc`, a `harness {` line with
`"connected":false` comes before the first line with
`"actionStatus":"That setting does not take this value."`, and no line of the
output holds `Values`. The negative control is the same run with the second
argument of `Model.commandFailureText` in the run's copy of `Service.qml`,
`commandProcess.command[0] === Model.SET_PROGRAM`, replaced by
`root.daemonCurrent`:
the panel has read the old daemon's document by the exit, so it words the
refusal as `pods-ctl`'s, and `actionStatus` holds the `Values` line.

## changes_made_while_a_command_runs_wait_their_turn

The `pods` stub takes one second for every change and refuses the noise
change as the daemon does for pods that are out of the ear:

```bash
cat > "$run/bin/pods" <<STUB
#!/bin/sh
echo "\$*" >> "$run/pods.log"
sleep 1
case "\$*" in *noise*) echo 'The AirPods are not in an ear.' >&2; exit 1 ;; esac
STUB
publish "$current"
rm -f -- "$run/pods.log" "$run/pods-ctl.log"
"${sandbox[@]}" PATH="$run/bin:/usr/bin" PODS_HARNESS_CHANGE="noise anc,ca on,onebud on" PODS_HARNESS_SECONDS=9 \
  qs --no-color -p "$run/config" > "$run/out" 2>&1
grep -F 'harness' "$run/out"; cat "$run/pods.log"
```

Passes when `pods.log` holds three lines, in order `set noise anc`,
`set conversational_awareness true` and `set one_bud_anc true`, and when
the `harness {` lines read, in order: `"noiseMode":1` with both switches
`true` (all three shown at once), then a line with
`"actionStatus":"The AirPods are not in an ear."` and `"noiseMode":2` whose
switches are still `true` (only the refused change let go), and both
switches still `true` when `"actionStatus":""` comes. The stub writes no
document, so both switches fall back to `false` once the 4 s hold of the last
change ends.

The negative control is the same run with `Service.qml` and `Model.js` of
`ca6bec9`, the commit this branch starts from (`git show ca6bec9:Service.qml`,
the same for `Model.js`), in the run's config folder. That service keeps one
waiting change, the last one made, and drops it when the running change is
refused, so `pods.log` holds the one line `set noise anc`. Every later commit
of the branch already sends the waiting changes, so its files give three lines.

## a_repeated_refusal_fires_action_status_again

The `pods` stub refuses every change with the same sentence as the daemon
writes for pods out of the ear:

```bash
cat > "$run/bin/pods" <<STUB
#!/bin/sh
echo "\$*" >> "$run/pods.log"
echo 'The AirPods are not in an ear.' >&2
exit 1
STUB
publish "$current"
rm -f -- "$run/pods.log" "$run/pods-ctl.log"
"${sandbox[@]}" PATH="$run/bin:/usr/bin" PODS_HARNESS_CHANGE="noise anc,noise transparency" PODS_HARNESS_SECONDS=5 \
  qs --no-color -p "$run/config" > "$run/out" 2>&1
grep -F 'harness {' "$run/out" | grep -c -F '"actionStatus":"The AirPods are not in an ear."'
cat "$run/pods.log"
```

Passes when `pods.log` holds `set noise anc` and `set noise transparency`
and the count of `harness {` lines holding that `actionStatus` is 2. Both
refusals carry the same text inside the 2.2 s status lifetime; without
clearing `actionStatus` before assigning it, QML skips the second change
signal and the count is 1.
