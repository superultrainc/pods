// No QML imports on purpose, so every function here runs in a plain JS harness.

var NOISE_OFF = 0
var NOISE_ANC = 1
var NOISE_TRANSPARENCY = 2
var NOISE_ADAPTIVE = 3
var NOISE_UNKNOWN = -1

var LID_OPEN = 0
var LID_CLOSED = 1
var LID_UNKNOWN = 2

var EAR_PAUSE_ONE_OUT = 0
var EAR_PAUSE_BOTH_OUT = 1
var EAR_DISABLED = 2

// Highest schema_version this widget knows how to read.
var SUPPORTED_SCHEMA = 1

// Level the daemon reports when a pod or the case has not been heard from.
var LEVEL_UNKNOWN = -1

// At or below this a pod that is not charging draws in the negative colour.
var LOW_BATTERY_PERCENT = 20

// The Adaptive slider and the wheel move in steps of this many percent.
var ADAPTIVE_STEP = 5
var ADAPTIVE_MAX = 100

// EX_UNAVAILABLE from sysexits.h, which pods returns when no daemon accepts the connection.
var DAEMON_UNAVAILABLE = 69

var LABEL_BATTERY = "Battery"
var LABEL_LISTENING_MODE = "Listening mode"
var LABEL_ADAPTIVE_NOISE = "Adaptive noise"
var LABEL_CONVERSATION_AWARENESS = "Conversation Awareness"
var CAPTION_CONVERSATION_AWARENESS = "Lower the volume when you start talking"
var LABEL_ONE_BUD_ANC = "One-Bud ANC"
var CAPTION_ONE_BUD_ANC = "Keep noise cancellation on with one pod in"
var LABEL_EAR_DETECTION = "Ear detection"
var LABEL_LEFT = "Left"
var LABEL_RIGHT = "Right"
var LABEL_CASE = "Case"
var LABEL_HEADPHONES = "Headphones"
var DEFAULT_NAME = "AirPods"
var CONNECTED_TEXT = "Connected"
var NOT_CONNECTED_TEXT = "Not connected"
var DAEMON_DOWN_TEXT = "Pods is not running"
var DAEMON_DOWN_GUIDANCE = "Run systemctl --user start podsd to see your AirPods."

// Longest error the popup shows, and the cut that leaves room for the ellipsis.
var MAX_ERROR_CHARS = 140
var ELIDED_ERROR_CHARS = 137

// Plasma runs executable sources through sh, so every command is built from these fixed words only.
var PODS_PREFIX = "PATH=\"$HOME/.local/bin:$PATH\" pods"
var STATUS_COMMAND = PODS_PREFIX + " status"

var MODE_WORDS = ["off", "anc", "transparency", "adaptive"]
var EAR_WORDS = ["one", "both", "off"]
var SWITCH_KEYS = ["conversational_awareness", "one_bud_anc"]

// Plasmoid.status names, mapped onto PlasmaCore.Types in main.qml.
var STATUS_ACTIVE = "active"
var STATUS_PASSIVE = "passive"
var STATUS_ATTENTION = "attention"

function defaultPod() {
  return { level: LEVEL_UNKNOWN, charging: false, inEar: false }
}

// Full shape on every path, so the widget never reads undefined off a parse failure.
function defaultStatus() {
  return {
    ok: false,
    lastError: "",
    connected: false,
    deviceName: "",
    modelName: "",
    modelInt: 0,
    isProSeries: false,
    isHeadset: false,
    supportsNoiseOff: true,
    supportsNoiseControl: true,
    supportsAdaptive: false,
    supportsConversationalAwareness: false,
    supportsOneBudANC: false,
    noiseMode: NOISE_UNKNOWN,
    adaptiveNoiseLevel: 0,
    oneBudANC: false,
    conversationalAwareness: false,
    earDetectionBehavior: EAR_PAUSE_ONE_OUT,
    lidState: LID_UNKNOWN,
    left: defaultPod(),
    right: defaultPod(),
    caseBattery: defaultPod(),
    headset: defaultPod()
  }
}

function intOr(value, fallback) {
  var n = parseInt(value, 10)
  return isFinite(n) ? n : fallback
}

// A daemon older than the capability keys sends nothing, which is not the same as false.
function boolOr(value, fallback) {
  return value === undefined ? fallback : value === true
}

// available:false means the daemon stopped hearing this part, so its other fields are stale too.
function podFrom(raw) {
  var pod = defaultPod()
  if (!raw || typeof raw !== "object" || raw.available !== true) return pod
  pod.level = Math.max(LEVEL_UNKNOWN, Math.min(100, intOr(raw.level, LEVEL_UNKNOWN)))
  pod.charging = raw.charging === true
  pod.inEar = raw.in_ear === true
  return pod
}

// Sample input, the line `pods status` prints (counters trimmed):
// {"adaptive_noise_level":50,"case":{"available":true,"charging":false,"level":100},"connected":true,
//  "conversational_awareness":true,"device_name":"Test's AirPods Pro","ear_detection_behavior":0,
//  "is_pro_series":true,"left":{"available":true,"charging":false,"in_ear":true,"level":79},"lid_state":2,
//  "model_int":11,"model_name":"AirPods Pro 3","noise_mode":1,"one_bud_anc_mode":true,
//  "right":{"available":true,"charging":true,"in_ear":false,"level":100},"schema_version":1,
//  "supports_adaptive":true,"supports_noise_off":false}
// AirPods Max instead send "is_headset":true and "headset":{"available":true,"charging":false,"level":100}.
function parseStatus(raw) {
  var status = defaultStatus()
  var text = String(raw || "").trim()
  if (text === "") {
    status.lastError = "Pods returned an empty status"
    return status
  }
  var parsed
  try {
    parsed = JSON.parse(text)
  } catch (e) {
    status.lastError = "Could not read the pods status"
    return status
  }
  if (!parsed || typeof parsed !== "object" || parsed.schema_version === undefined) {
    status.lastError = "The pods status carried no schema_version"
    return status
  }
  var schema = intOr(parsed.schema_version, 0)
  if (schema > SUPPORTED_SCHEMA) {
    status.lastError = "Pods speaks status schema " + schema + ", this widget reads " + SUPPORTED_SCHEMA
    return status
  }
  status.ok = true
  status.connected = parsed.connected === true
  status.deviceName = String(parsed.device_name || "")
  status.modelName = String(parsed.model_name || "")
  status.modelInt = intOr(parsed.model_int, 0)
  status.isProSeries = parsed.is_pro_series === true
  status.isHeadset = parsed.is_headset === true
  status.supportsNoiseOff = parsed.supports_noise_off !== false
  status.supportsNoiseControl = boolOr(parsed.supports_noise_control, true)
  status.supportsAdaptive = boolOr(parsed.supports_adaptive, status.isProSeries)
  status.supportsConversationalAwareness = boolOr(parsed.supports_conversational_awareness, status.isProSeries)
  status.supportsOneBudANC = boolOr(parsed.supports_one_bud_anc, status.isProSeries)
  status.noiseMode = intOr(parsed.noise_mode, NOISE_UNKNOWN)
  status.adaptiveNoiseLevel = snapAdaptive(intOr(parsed.adaptive_noise_level, 0))
  status.oneBudANC = parsed.one_bud_anc_mode === true
  status.conversationalAwareness = parsed.conversational_awareness === true
  status.earDetectionBehavior = intOr(parsed.ear_detection_behavior, EAR_PAUSE_ONE_OUT)
  status.lidState = intOr(parsed.lid_state, LID_UNKNOWN)
  status.left = podFrom(parsed.left)
  status.right = podFrom(parsed.right)
  status.caseBattery = podFrom(parsed["case"])
  status.headset = podFrom(parsed.headset)
  return status
}

// Sample input: exit 0 with the status line on stdout, or exit 69 with "pods is not running" on stderr.
function readStatus(exitCode, stdout) {
  if (exitCode !== 0) return { daemonUp: false, status: defaultStatus() }
  return { daemonUp: true, status: parseStatus(stdout) }
}

function iconName(status) {
  if (status.isHeadset) return "pods-max-symbolic"
  if (status.isProSeries) return "pods-pro-symbolic"
  return "pods-buds-symbolic"
}

function displayName(status) {
  return status.modelName || status.deviceName || DEFAULT_NAME
}

// The parts the bar summarises: the cups of a Max, otherwise the two pods and never the case.
function budParts(status) {
  return status.isHeadset ? [status.headset] : [status.left, status.right]
}

function hasBattery(status) {
  var parts = status.isHeadset ? [status.headset] : [status.left, status.right, status.caseBattery]
  for (var i = 0; i < parts.length; i++) {
    if (parts[i].level !== LEVEL_UNKNOWN) return true
  }
  return false
}

function isLow(level, charging) {
  return level !== LEVEL_UNKNOWN && level <= LOW_BATTERY_PERCENT && !charging
}

// The lowest heard pod, which is the number the bar shows and the one that drains first.
function panelBattery(status) {
  var lowest = null
  var parts = budParts(status)
  for (var i = 0; i < parts.length; i++) {
    if (parts[i].level === LEVEL_UNKNOWN) continue
    if (lowest === null || parts[i].level < lowest.level) lowest = parts[i]
  }
  if (lowest === null) return { level: LEVEL_UNKNOWN, text: "", low: false }
  return { level: lowest.level, text: lowest.level + "%", low: isLow(lowest.level, lowest.charging) }
}

function levelText(level) {
  return level === LEVEL_UNKNOWN ? "--" : String(level) + "%"
}

function podMeta(pod) {
  if (pod.charging) return "Charging"
  if (pod.inEar) return "In ear"
  return ""
}

function caseMeta(status) {
  if (status.lidState === LID_OPEN) return "Open"
  if (status.lidState === LID_CLOSED) return "Closed"
  return status.caseBattery.charging ? "Charging" : ""
}

function batteryRow(label, pod, meta) {
  return {
    label: label,
    level: pod.level,
    text: levelText(pod.level),
    fraction: Math.max(0, pod.level) / 100,
    meta: meta,
    low: isLow(pod.level, pod.charging)
  }
}

// Only heard parts get a row, so a case left at home does not draw an empty bar.
function batteryRows(status) {
  if (status.isHeadset) {
    if (status.headset.level === LEVEL_UNKNOWN) return []
    return [batteryRow(LABEL_HEADPHONES, status.headset, status.headset.charging ? "Charging" : "")]
  }
  var rows = []
  if (status.left.level !== LEVEL_UNKNOWN) rows.push(batteryRow(LABEL_LEFT, status.left, podMeta(status.left)))
  if (status.right.level !== LEVEL_UNKNOWN) rows.push(batteryRow(LABEL_RIGHT, status.right, podMeta(status.right)))
  if (status.caseBattery.level !== LEVEL_UNKNOWN) rows.push(batteryRow(LABEL_CASE, status.caseBattery, caseMeta(status)))
  return rows
}

function noiseModeName(mode) {
  if (mode === NOISE_OFF) return "Off"
  if (mode === NOISE_ANC) return "Noise Cancellation"
  if (mode === NOISE_TRANSPARENCY) return "Transparency"
  if (mode === NOISE_ADAPTIVE) return "Adaptive"
  return "Unknown"
}

// The one list the rows and the middle-click cycle are built from, in the order the popup draws them.
function availableModes(status) {
  if (!status.connected || !status.supportsNoiseControl) return []
  var modes = []
  if (status.supportsNoiseOff) modes.push(NOISE_OFF)
  modes.push(NOISE_TRANSPARENCY)
  if (status.supportsAdaptive) modes.push(NOISE_ADAPTIVE)
  modes.push(NOISE_ANC)
  return modes
}

// An unknown current mode has no next one, so the cycle starts at the head instead.
function nextMode(status) {
  var modes = availableModes(status)
  if (modes.length === 0) return NOISE_UNKNOWN
  var at = modes.indexOf(status.noiseMode)
  return at < 0 ? modes[0] : modes[(at + 1) % modes.length]
}

function snapAdaptive(level) {
  var n = Number(level)
  if (!isFinite(n)) return 0
  return Math.max(0, Math.min(ADAPTIVE_MAX, Math.round(n / ADAPTIVE_STEP) * ADAPTIVE_STEP))
}

function stepAdaptive(level, steps) {
  return snapAdaptive(snapAdaptive(level) + steps * ADAPTIVE_STEP)
}

// A Max has one cup pair, so its only choice is whether taking it off pauses playback.
function earOptions(isHeadset) {
  if (isHeadset) {
    return [
      { behavior: EAR_PAUSE_ONE_OUT, label: "Pause when removed" },
      { behavior: EAR_DISABLED, label: "Never pause" }
    ]
  }
  return [
    { behavior: EAR_PAUSE_ONE_OUT, label: "Pause when one is out" },
    { behavior: EAR_PAUSE_BOTH_OUT, label: "Pause when both are out" },
    { behavior: EAR_DISABLED, label: "Never pause" }
  ]
}

// A Max reporting "both" still pauses when removed, so it selects that row.
function earOptionIndex(isHeadset, behavior) {
  if (isHeadset && behavior === EAR_PAUSE_BOTH_OUT) return 0
  var options = earOptions(isHeadset)
  for (var i = 0; i < options.length; i++) {
    if (options[i].behavior === behavior) return i
  }
  return -1
}

function showsEarDetection(status) {
  return status.connected && status.modelInt > 0
}

function subtitle(daemonUp, status) {
  if (!daemonUp) return DAEMON_DOWN_TEXT
  if (!status.ok) return status.lastError
  if (!status.connected) return NOT_CONNECTED_TEXT
  if (availableModes(status).indexOf(status.noiseMode) >= 0) return noiseModeName(status.noiseMode)
  return CONNECTED_TEXT
}

// Passive lets the system tray fold the widget away while there is nothing to show.
function plasmoidStatus(daemonUp, status) {
  if (!daemonUp || !status.ok) return STATUS_ACTIVE
  if (!status.connected && !hasBattery(status)) return STATUS_PASSIVE
  if (panelBattery(status).low) return STATUS_ATTENTION
  return STATUS_ACTIVE
}

// The one command string for a change, or "" when any part is off the whitelist.
function setCommand(key, value) {
  var word = ""
  if (key === "noise") {
    word = MODE_WORDS[MODE_WORDS.indexOf(String(value))] || ""
  } else if (key === "ear_detection") {
    word = EAR_WORDS[EAR_WORDS.indexOf(String(value))] || ""
  } else if (SWITCH_KEYS.indexOf(key) >= 0) {
    if (value === true || value === "on" || value === "true") word = "true"
    else if (value === false || value === "off" || value === "false") word = "false"
  } else if (key === "adaptive_level") {
    var text = String(value)
    var level = parseInt(text, 10)
    if (/^[0-9]{1,3}$/.test(text) && level <= ADAPTIVE_MAX && level % ADAPTIVE_STEP === 0) word = String(level)
  } else {
    return ""
  }
  if (word === "") return ""
  return PODS_PREFIX + " set " + key + " " + word
}

function modeCommand(mode) {
  return mode >= 0 && mode < MODE_WORDS.length ? setCommand("noise", MODE_WORDS[mode]) : ""
}

function earCommand(behavior) {
  return behavior >= 0 && behavior < EAR_WORDS.length ? setCommand("ear_detection", EAR_WORDS[behavior]) : ""
}

function adaptiveCommand(level) {
  return setCommand("adaptive_level", snapAdaptive(level))
}

function switchCommand(key, on) {
  return setCommand(key, on === true)
}

// A copy with one field replaced, so a click shows at once and the next poll can overwrite it.
function withField(status, field, value) {
  var copy = {}
  for (var key in status) copy[key] = status[key]
  copy[field] = value
  return copy
}

// Holds a pending value over polls that still report the old one; cleared once the daemon agrees.
function settle(status, pending) {
  if (!pending || !status.ok || !(pending.field in status)) return { status: status, pending: null }
  if (status[pending.field] === pending.value) return { status: status, pending: null }
  return { status: withField(status, pending.field, pending.value), pending: pending }
}

function elideError(text) {
  var value = String(text || "").replace(/\s+/g, " ").trim()
  return value.length > MAX_ERROR_CHARS ? value.substring(0, ELIDED_ERROR_CHARS) + "…" : value
}

// The refusal is the first line: "That setting does not take this value.\nValues: off, anc, ...\n".
function commandFailureText(exitCode, stderr) {
  if (exitCode === DAEMON_UNAVAILABLE) return DAEMON_DOWN_TEXT
  var first = elideError(String(stderr || "").split("\n")[0])
  return first || "Pods refused the change"
}

// Kirigami.InlineMessage draws its text as AutoText, so it gets escaped markup that always renders literally.
function inlineMessageText(text) {
  var value = String(text || "")
  if (value === "") return ""
  var escaped = value.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;")
  return "<p>" + escaped + "</p>"
}
