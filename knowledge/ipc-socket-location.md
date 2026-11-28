---
type: reference
title: The daemon control socket lives under XDG_RUNTIME_DIR
description: Why the socket moved off /tmp and how the shared Rust client and daemon resolve it
tags: [pods, ipc, security]
status: stable
verified:
  - by: inspecting crates/daemon/src/ipc_path.rs and running the client/daemon integration tests
    at: 2026-11-28
---

# Why XDG_RUNTIME_DIR

An earlier daemon listened under `/tmp`, which put the control channel at a
predictable world-visible path. The daemon now binds
`$XDG_RUNTIME_DIR/pods.sock`, which on a systemd session is
`/run/user/<uid>`, mode 0700.

# Shared path resolution

The Rust daemon and client both call `socket_path` in
[`crates/daemon/src/ipc_path.rs`](../crates/daemon/src/ipc_path.rs). If
`XDG_RUNTIME_DIR` is unset or empty, the command exits with a diagnostic.
The unit tests pin the path calculation and the integration tests run the real
client and daemon against temporary runtime directories.
