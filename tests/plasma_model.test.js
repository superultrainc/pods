// Run with: deno test --allow-read tests/plasma_model.test.js
// PodsModel.js has no exports, so the harness evaluates it directly, the way QML imports it.

const source = Deno.readTextFileSync(
  new URL("../packaging/plasma-widget/com.superwhisper.pods/contents/ui/PodsModel.js", import.meta.url),
)
const names = [...source.matchAll(/^(?:function|var) ([A-Za-z_][A-Za-z0-9_]*)/gm)].map((match) => match[1])
const Model = new Function(source + "; return { " + names.join(", ") + " }")()

function assertEq(actual, expected, label) {
  if (JSON.stringify(actual) !== JSON.stringify(expected)) {
    throw new Error(`${label}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`)
  }
}

function statusLine(overrides = {}) {
  return JSON.stringify({
    schema_version: 1,
    connected: true,
    device_name: "Test AirPods Pro",
    model_name: "AirPods Pro 2",
    model_int: 12,
    is_pro_series: true,
    supports_noise_control: true,
    supports_noise_off: true,
    supports_adaptive: true,
    supports_conversational_awareness: true,
    supports_one_bud_anc: true,
    noise_mode: 1,
    adaptive_noise_level: 50,
    conversational_awareness: false,
    ear_detection_behavior: 0,
    one_bud_anc_mode: false,
    lid_state: 2,
    left: { available: true, level: 60, charging: false, in_ear: true },
    right: { available: true, level: 18, charging: false, in_ear: false },
    case: { available: true, level: 90, charging: true },
    headset: { available: false, level: 0, charging: false },
    ...overrides,
  })
}

const maxLine = statusLine({
  model_name: "AirPods Max",
  model_int: 10,
  is_pro_series: false,
  is_headset: true,
  supports_adaptive: false,
  supports_conversational_awareness: false,
  supports_one_bud_anc: false,
  left: { available: false },
  right: { available: false },
  case: { available: false },
  headset: { available: true, level: 55, charging: false },
})

Deno.test("parse failures keep the full default shape", () => {
  const shape = Object.keys(Model.defaultStatus())
  for (
    const [raw, error] of [
      ["", "Pods returned an empty status"],
      ["{not json", "Could not read the pods status"],
      ["[]", "The pods status carried no schema_version"],
      ["null", "The pods status carried no schema_version"],
      ['{"schema_version":2}', "Pods speaks status schema 2, this widget reads 1"],
    ]
  ) {
    const status = Model.parseStatus(raw)
    assertEq(status.ok, false, `${raw} ok`)
    assertEq(status.lastError, error, `${raw} error`)
    assertEq(Object.keys(status), shape, `${raw} shape`)
  }
})

Deno.test("parse reads the live fields and drops stale parts", () => {
  const status = Model.parseStatus(statusLine({ right: { available: false, level: 40, charging: true } }))
  assertEq(status.ok, true, "ok")
  assertEq(status.modelName, "AirPods Pro 2", "model")
  assertEq(status.left, { level: 60, charging: false, inEar: true }, "left")
  assertEq(status.right, { level: -1, charging: false, inEar: false }, "stale right")
  assertEq(status.caseBattery, { level: 90, charging: true, inEar: false }, "case")
  const old = Model.parseStatus('{"schema_version":1,"connected":true,"is_pro_series":true}')
  assertEq([old.supportsAdaptive, old.supportsOneBudANC, old.supportsNoiseOff], [true, true, true], "older daemon")
  const clamped = Model.parseStatus(statusLine({ left: { available: true, level: 250 } }))
  assertEq(clamped.left.level, 100, "level clamp")
})

Deno.test("readStatus treats any failed run as a stopped daemon", () => {
  assertEq(Model.readStatus(69, "").daemonUp, false, "exit 69")
  assertEq(Model.readStatus(127, "").daemonUp, false, "pods missing")
  const read = Model.readStatus(0, statusLine())
  assertEq([read.daemonUp, read.status.ok], [true, true], "exit 0")
})

Deno.test("panel battery is the lowest pod and turns low at 20 percent", () => {
  const status = Model.parseStatus(statusLine())
  assertEq(Model.panelBattery(status), { level: 18, text: "18%", low: true }, "lowest")
  const charging = Model.parseStatus(statusLine({ right: { available: true, level: 18, charging: true } }))
  assertEq(Model.panelBattery(charging).low, false, "charging is never low")
  const edge = Model.parseStatus(statusLine({ right: { available: true, level: 20 } }))
  assertEq(Model.panelBattery(edge).low, true, "20 is low")
  const above = Model.parseStatus(statusLine({ right: { available: true, level: 21 } }))
  assertEq(Model.panelBattery(above).low, false, "21 is not")
  const caseOnly = Model.parseStatus(statusLine({ left: { available: false }, right: { available: false } }))
  assertEq(Model.panelBattery(caseOnly), { level: -1, text: "", low: false }, "case is not summarised")
  assertEq(Model.panelBattery(Model.parseStatus(maxLine)).text, "55%", "headset")
})

Deno.test("battery rows carry labels, meta and the case lid", () => {
  const rows = Model.batteryRows(Model.parseStatus(statusLine({ lid_state: 1 })))
  assertEq(rows.map((row) => [row.label, row.text, row.meta, row.low]), [
    ["Left", "60%", "In ear", false],
    ["Right", "18%", "", true],
    ["Case", "90%", "Closed", false],
  ], "rows")
  assertEq(rows[0].fraction, 0.6, "fraction")
  const unknownLid = Model.batteryRows(Model.parseStatus(statusLine()))
  assertEq(unknownLid[2].meta, "Charging", "case charging without a lid state")
  const max = Model.batteryRows(Model.parseStatus(maxLine))
  assertEq(max.map((row) => [row.label, row.text, row.meta]), [["Headphones", "55%", ""]], "headset")
  assertEq(Model.batteryRows(Model.defaultStatus()), [], "nothing heard")
})

Deno.test("icons, names and subtitles", () => {
  const pro = Model.parseStatus(statusLine())
  assertEq(Model.iconName(pro), "pods-pro-symbolic", "pro icon")
  assertEq(Model.iconName(Model.parseStatus(maxLine)), "pods-max-symbolic", "max icon")
  assertEq(Model.iconName(Model.parseStatus(statusLine({ is_pro_series: false }))), "pods-buds-symbolic", "buds icon")
  assertEq(Model.displayName(Model.parseStatus(statusLine({ model_name: "" }))), "Test AirPods Pro", "device name")
  assertEq(Model.displayName(Model.defaultStatus()), "AirPods", "fallback name")
  assertEq(Model.subtitle(false, pro), "Pods is not running", "down")
  assertEq(Model.subtitle(true, pro), "Noise Cancellation", "mode")
  assertEq(Model.subtitle(true, Model.parseStatus(statusLine({ connected: false }))), "Not connected", "away")
  assertEq(Model.subtitle(true, Model.parseStatus(statusLine({ supports_noise_control: false }))), "Connected", "no modes")
  assertEq(Model.subtitle(true, Model.parseStatus("{")), "Could not read the pods status", "bad line")
})

Deno.test("listening modes keep the popup order and cycle within it", () => {
  const status = Model.parseStatus(statusLine())
  assertEq(Model.availableModes(status).map(Model.noiseModeName), [
    "Off",
    "Transparency",
    "Adaptive",
    "Noise Cancellation",
  ], "order")
  const pro3 = Model.parseStatus(statusLine({ supports_noise_off: false }))
  assertEq(Model.availableModes(pro3), [Model.NOISE_TRANSPARENCY, Model.NOISE_ADAPTIVE, Model.NOISE_ANC], "no off")
  assertEq(Model.availableModes(Model.parseStatus(statusLine({ connected: false }))), [], "away")
  assertEq(Model.nextMode(status), Model.NOISE_OFF, "anc wraps to off")
  assertEq(Model.nextMode(Model.parseStatus(statusLine({ noise_mode: 2 }))), Model.NOISE_ADAPTIVE, "transparency")
  assertEq(Model.nextMode(Model.parseStatus(statusLine({ noise_mode: -1 }))), Model.NOISE_OFF, "unknown starts at head")
  assertEq(Model.nextMode(Model.parseStatus(statusLine({ supports_noise_control: false }))), -1, "none")
})

Deno.test("adaptive level snaps to 5 percent and clamps", () => {
  assertEq([0, 2, 3, 47, 48, 99, 140, -8].map(Model.snapAdaptive), [0, 0, 5, 45, 50, 100, 100, 0], "snap")
  assertEq(Model.snapAdaptive("abc"), 0, "garbage")
  assertEq(Model.stepAdaptive(50, 1), 55, "up")
  assertEq(Model.stepAdaptive(50, -3), 35, "down three")
  assertEq(Model.stepAdaptive(98, 1), 100, "top")
  assertEq(Model.stepAdaptive(2, -1), 0, "bottom")
  assertEq(Model.parseStatus(statusLine({ adaptive_noise_level: 37 })).adaptiveNoiseLevel, 35, "parsed level snaps")
})

Deno.test("ear detection copy follows the model", () => {
  assertEq(Model.earOptions(false).map((option) => option.label), [
    "Pause when one is out",
    "Pause when both are out",
    "Never pause",
  ], "buds")
  assertEq(Model.earOptions(true).map((option) => [option.label, option.behavior]), [
    ["Pause when removed", 0],
    ["Never pause", 2],
  ], "max")
  assertEq([0, 1, 2, 7].map((behavior) => Model.earOptionIndex(false, behavior)), [0, 1, 2, -1], "buds index")
  assertEq([0, 1, 2].map((behavior) => Model.earOptionIndex(true, behavior)), [0, 0, 1], "max index")
  assertEq(Model.showsEarDetection(Model.parseStatus(statusLine())), true, "connected")
  assertEq(Model.showsEarDetection(Model.parseStatus(statusLine({ model_int: 0 }))), false, "unidentified")
})

Deno.test("plasmoid status hides, warns and stays visible when down", () => {
  const status = Model.parseStatus(statusLine())
  assertEq(Model.plasmoidStatus(false, Model.defaultStatus()), "active", "down stays visible")
  assertEq(Model.plasmoidStatus(true, Model.parseStatus("{")), "active", "bad line stays visible")
  const nothing = Model.parseStatus('{"schema_version":1,"connected":false}')
  assertEq(Model.plasmoidStatus(true, nothing), "passive", "nothing nearby")
  const away = Model.parseStatus(statusLine({ connected: false, right: { available: true, level: 80 } }))
  assertEq(Model.plasmoidStatus(true, away), "active", "advertising")
  assertEq(Model.plasmoidStatus(true, status), "attention", "low")
  const fine = Model.parseStatus(statusLine({ right: { available: true, level: 80 } }))
  assertEq(Model.plasmoidStatus(true, fine), "active", "fine")
})

Deno.test("commands are built only from whitelisted words", () => {
  const prefix = 'PATH="$HOME/.local/bin:$PATH" pods'
  assertEq(Model.STATUS_COMMAND, prefix + " status", "status")
  assertEq(Model.modeCommand(Model.NOISE_ADAPTIVE), prefix + " set noise adaptive", "mode")
  assertEq(Model.modeCommand(Model.NOISE_ANC), prefix + " set noise anc", "anc")
  assertEq(Model.modeCommand(9), "", "mode out of range")
  assertEq(Model.earCommand(1), prefix + " set ear_detection both", "ear")
  assertEq(Model.earCommand(-1), "", "ear out of range")
  assertEq(Model.adaptiveCommand(47), prefix + " set adaptive_level 45", "adaptive snaps")
  assertEq(Model.switchCommand("one_bud_anc", true), prefix + " set one_bud_anc true", "switch on")
  assertEq(Model.switchCommand("conversational_awareness", false), prefix + " set conversational_awareness false", "off")
  assertEq(Model.setCommand("one_bud_anc", "on"), prefix + " set one_bud_anc true", "on word")
  assertEq(Model.setCommand("conversational_awareness", "off"), prefix + " set conversational_awareness false", "off word")
  for (
    const [key, value] of [
      ["noise", "anc; rm -rf ~"],
      ["noise", "cycle"],
      ["noise", "$(id)"],
      ["ear_detection", "one\nboth"],
      ["adaptive_level", "47"],
      ["adaptive_level", "105"],
      ["adaptive_level", "-5"],
      ["adaptive_level", "5 ; id"],
      ["adaptive_level", "0x10"],
      ["one_bud_anc", "yes"],
      ["microphone", "auto"],
      ["noise; id", "anc"],
    ]
  ) {
    assertEq(Model.setCommand(key, value), "", `${JSON.stringify(key)} ${JSON.stringify(value)}`)
  }
})

Deno.test("optimistic values hold until the daemon agrees", () => {
  const status = Model.parseStatus(statusLine())
  const shown = Model.withField(status, "noiseMode", Model.NOISE_TRANSPARENCY)
  assertEq([shown.noiseMode, status.noiseMode], [2, 1], "copy leaves the source alone")
  const pending = { field: "noiseMode", value: Model.NOISE_TRANSPARENCY }
  const held = Model.settle(status, pending)
  assertEq([held.status.noiseMode, held.pending], [2, pending], "old poll is held over")
  const agreed = Model.settle(Model.parseStatus(statusLine({ noise_mode: 2 })), pending)
  assertEq([agreed.status.noiseMode, agreed.pending], [2, null], "agreement clears")
  assertEq(Model.settle(status, null).pending, null, "nothing pending")
  assertEq(Model.settle(Model.parseStatus("{"), pending).status.noiseMode, -1, "bad line is not overridden")
  assertEq(Model.settle(status, { field: "bogus", value: 1 }).status.bogus, undefined, "unknown field ignored")
})

Deno.test("errors collapse to one sentence", () => {
  assertEq(Model.commandFailureText(69, "anything"), "Pods is not running", "down")
  assertEq(
    Model.commandFailureText(2, "That setting does not take this value.\nValues: off, anc\n"),
    "That setting does not take this value.",
    "first line",
  )
  assertEq(Model.commandFailureText(1, ""), "Pods refused the change", "empty")
  const long = Model.commandFailureText(1, "x".repeat(400))
  assertEq([long.length, long.endsWith("…")], [138, true], "elided")
  assertEq(Model.elideError("  a \t b  "), "a b", "whitespace")
})

Deno.test("inline message text renders markup literally", () => {
  assertEq(Model.inlineMessageText(""), "", "empty")
  assertEq(Model.inlineMessageText('<b>x</b> & "y"'), "<p>&lt;b&gt;x&lt;/b&gt; &amp; &quot;y&quot;</p>", "escaped")
})
