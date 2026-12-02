# Changelog

## [1.0.1] - 2026-12-02

- Start the systemd user service on hosts that restrict capabilities in
  unprivileged user namespaces, including Ubuntu 24.04 (#84) (#82, @timeteos).
- Preserve custom systemd units during home installation and removal (#48).
  Keep legacy links in bin directories outside the user's home (#75), and
  clean up Pods' PATH files on systems without diffutils (#77).
- Allow the Home Manager module to evaluate with either desktop integration
  disabled (#45).
- Recover from missed microphone cycles to avoid cutting off the end of a
  dictation (#52). Wait for current audio card information before asking for
  audio after reconnecting (#47).
- Queue listening control changes and show refusals in GNOME Shell and Plasma
  (#38). In Plasma, keep pending Adaptive level changes through status
  refreshes and move the slider in 5% steps per wheel notch (#51, #72).
- Hide Ear detection in Omarchy when the AirPods model is unknown (#61).
  Improve contrast for low-battery percentages and show repeated refusals
  from the bar widget (#57, #56).

### Thanks

Thanks to @timeteos for reporting and diagnosing the restricted user-namespace
capability issue (#82).

## [1.0.0] - 2026-11-30

First public release of Pods for Linux. It provides AirPods battery and listening
controls, ear detection, and high-resolution microphone capture alongside
Bluetooth stereo playback, with integrations for Omarchy, GNOME Shell, KDE
Plasma, and system trays.
