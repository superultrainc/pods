//! The private `PipeWire` server a source suite starts in the session's runtime directory, where the daemon finds it, and the daemon's node as `pw-dump` shows it.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use pods_fake::Profile;
use pods_pwrig::{Recorder, Server, node_names, states_latency};
use pods_samples::MODEL_NUMBER;
use rustix::process::Pid;
use serde_json::{Value, json};

use super::rig::{Device, Rig};
use super::uplink::{link, rig_with, wait_mic};
use super::{HANG_LIMIT, POLL, pause, run_to_end, wait_for};

const LINK_TYPE: &str = "PipeWire:Interface:Link";

/// The server in the session's runtime directory, ended before the rig when the test holds it in a binding after the rig's.
pub(crate) fn start(rig: &Rig) -> Server {
    Server::start(&rig.session().runtime_dir())
}

/// The daemon on a confirmed model under `auto`, so only a recorder wants the uplink, and the server up before the link.
pub(crate) fn ready() -> (Rig, Device, Server) {
    let (rig, device) = rig_with("auto", &[MODEL_NUMBER], Profile::default());
    let pipewire = start(&rig);
    link(&rig, &device);
    wait_node(&pipewire);
    wait_mic(&rig, "ready");
    (rig, device, pipewire)
}

/// Whether the library the daemon mapped states a process latency.
pub(crate) fn daemon_states_latency(daemon: Pid) -> bool {
    let maps = format!("/proc/{}/maps", daemon.as_raw_nonzero());
    states_latency(&PathBuf::from(maps))
}

/// The node the daemon makes for the sample pods.
pub(crate) fn node_name() -> String {
    format!("pods_input.{}", MODEL_NUMBER.to_lowercase())
}

pub(crate) fn wait_node(server: &Server) -> Value {
    server.wait_node(&node_name(), HANG_LIMIT)
}

pub(crate) fn wait_no_node(server: &Server) {
    server.wait_no_node(&node_name(), HANG_LIMIT);
}

/// Fails if the daemon's node shows at any point of `span` on `server`.
pub(crate) fn holds_no_node(server: &Server, span: Duration) {
    let started = Instant::now();
    while started.elapsed() < span {
        let names = node_names(&server.dump());
        assert!(
            !names.contains(&node_name()),
            "the node showed after {:?}: {names:?}",
            started.elapsed()
        );
        pause(POLL);
    }
}

/// Superwhisper's recorder on the node, linked by hand as no session manager runs.
pub(crate) fn record<'server>(rig: &Rig, server: &'server Server, file: &str) -> Recorder<'server> {
    let path = rig.session().dir.path().join(file);
    let recorder = Recorder::superwhisper(server, &node_name(), &path);
    server.link(&node_name(), recorder.node());
    recorder
}

/// The links of `dump` with `node` at either end.
// Sample input: `{"id":61,"type":"PipeWire:Interface:Link","info":{"output-node-id":57,"input-node-id":59}}`.
pub(crate) fn links_of(dump: &Value, node: &Value) -> Vec<Value> {
    let id = node["id"].clone();
    let objects = dump.as_array().unwrap();
    objects
        .iter()
        .filter(|object| object["type"] == LINK_TYPE)
        .filter(|link| link["info"]["output-node-id"] == id || link["info"]["input-node-id"] == id)
        .cloned()
        .collect()
}

const OUTPUT_PORT: (&str, &str) = ("Output", "-o");
const INPUT_PORT: (&str, &str) = ("Input", "-i");
const DSP_FORMAT: &str = "F32P";

fn run_tool(server: &Server, program: &str, args: &[&str]) -> String {
    let mut command = server.command(program);
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = run_to_end(&mut command);
    assert!(
        output.status.success(),
        "`{program} {args:?}` failed with {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap_or_else(|error| panic!("`{program} {args:?}` stdout was not UTF-8: {error}"))
}

// Sample input: `pods_input.a2031:output_MONO`, one `node:port` a line.
fn listed_ports(server: &Server, node: &str, flag: &str) -> Vec<String> {
    let prefix = format!("{node}:");
    run_tool(server, "pw-link", &[flag])
        .lines()
        .filter(|line| line.starts_with(&prefix))
        .map(str::to_owned)
        .collect()
}

// Sample input: `{"id":57,"info":{"params":{"EnumFormat":[{"mediaType":"audio","format":"S16LE","rate":16000,"channels":1}]}}}`.
fn prepare_ports(server: &Server, name: &str, (direction, flag): (&str, &str)) -> Vec<String> {
    let node = server.wait_node(name, HANG_LIMIT);
    let mut format = node
        .pointer("/info/params/EnumFormat/0")
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("node `{name}` offers no format: {node}"))
        .clone();
    let channels = format
        .get("channels")
        .and_then(Value::as_u64)
        .and_then(|count| usize::try_from(count).ok())
        .unwrap_or_else(|| panic!("node `{name}` has no channel count: {node}"));
    if listed_ports(server, name, flag).len() != channels {
        format.insert("format".to_owned(), Value::from(DSP_FORMAT));
        let config = json!({"direction": direction, "mode": "dsp", "format": format});
        let id = node
            .get("id")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| panic!("node `{name}` has no id: {node}"))
            .to_string();
        drop(run_tool(
            server,
            "pw-cli",
            &["set-param", &id, "PortConfig", &config.to_string()],
        ));
    }
    wait_for(&format!("ports of `{name}` ({direction})"), || {
        let ports = listed_ports(server, name, flag);
        (ports.len() == channels).then_some(ports)
    })
}

/// Prepares all three nodes' DSP ports first, then links `first` and `second` back to back.
pub(crate) fn link_pair(server: &Server, source: &str, first: &str, second: &str) {
    let outputs = prepare_ports(server, source, OUTPUT_PORT);
    let first_inputs = prepare_ports(server, first, INPUT_PORT);
    let second_inputs = prepare_ports(server, second, INPUT_PORT);
    for (target, inputs) in [(first, &first_inputs), (second, &second_inputs)] {
        assert_eq!(
            outputs.len(),
            inputs.len(),
            "`{source}` has ports {outputs:?} and `{target}` has ports {inputs:?}"
        );
        for (output, input) in outputs.iter().zip(inputs) {
            drop(run_tool(server, "pw-link", &[output, input]));
        }
    }
}
