import QtQuick
import Quickshell
import "Model.js" as Model

// Runs the plugin's own Service.qml against the state directory the run made and prints every change it reports.
ShellRoot {
  id: harness

  readonly property int defaultSeconds: 10
  readonly property int changeDelayMs: 1000
  readonly property int msPerSecond: 1000
  // Distinct codes so a run that refused to start is never read as a run that passed.
  readonly property int exitRefused: 2

  readonly property string stateHome: String(Quickshell.env("XDG_STATE_HOME") || "")
  readonly property string secondsText: String(Quickshell.env("PODS_HARNESS_SECONDS") || "")
  readonly property string change: String(Quickshell.env("PODS_HARNESS_CHANGE") || "")
  readonly property string runtimeDir: String(Quickshell.env("XDG_RUNTIME_DIR") || "")

  property var service: null

  // Deferred, because the engine is torn down on exit and this runs while the root is still being made.
  function refuse(reason) {
    console.log("harness refused: " + reason)
    Qt.callLater(function () { Qt.exit(harness.exitRefused) })
  }

  function seconds() {
    if (secondsText === "") return defaultSeconds
    return /^[1-9][0-9]*$/.test(secondsText) ? parseInt(secondsText, 10) : -1
  }

  function parentOf(path) {
    return path.replace(/\/+$/, "").replace(/\/[^\/]*$/, "")
  }

  // The client finds its daemon through XDG_RUNTIME_DIR, so a change is only sent from a runtime directory the run made.
  function runtimeIsPrivate() {
    return parentOf(stateHome) !== "" && parentOf(runtimeDir) === parentOf(stateHome)
  }

  // The released Model.js has only the verb, and its word after noise: is the word set takes.
  function noiseWord(mode) {
    return Model.noiseChange ? Model.noiseChange(mode).value : Model.noiseModeVerb(mode).split(":")[1]
  }

  // Sample input: "noise anc,ca on,onebud off", each change a key and a value, all sent in the same tick.
  function changes() {
    return change === "" ? [] : change.split(",")
  }

  // The noise mode one change names, such as "noise anc", or -1.
  function noiseModeOf(words) {
    for (var mode = Model.NOISE_OFF; mode <= Model.NOISE_ADAPTIVE; mode++) {
      if ("noise " + noiseWord(mode) === words) return mode
    }
    return -1
  }

  function switchWords() {
    return ["ca on", "ca off", "onebud on", "onebud off"]
  }

  function known(words) {
    return noiseModeOf(words) >= 0 || switchWords().indexOf(words) >= 0
  }

  // Goes through the same setter a click or a key reaches.
  function send(words) {
    var on = words.split(" ")[1] === "on"
    if (noiseModeOf(words) >= 0) service.setNoiseMode(noiseModeOf(words))
    else if (words.indexOf("ca ") === 0) service.setConversationalAwareness(on)
    else service.setOneBudANC(on)
  }

  function report() {
    console.log("harness " + JSON.stringify({
      daemonReachable: service.daemonReachable,
      connected: service.connected,
      lastError: service.lastError,
      actionStatus: service.actionStatus,
      schemaUnsupported: service.schemaUnsupported,
      noiseMode: service.noiseMode,
      conversationalAwareness: service.conversationalAwareness,
      oneBudANC: service.oneBudANC
    }))
  }

  Component.onCompleted: {
    // Checked before Service exists, because Service reads its file as soon as it is made.
    if (stateHome.charAt(0) !== "/") return refuse("XDG_STATE_HOME must be the absolute path of a directory this run made")
    if (seconds() < 0) return refuse("PODS_HARNESS_SECONDS must be a whole number of seconds above zero, got " + secondsText)
    if (!changes().every(known)) return refuse("PODS_HARNESS_CHANGE must hold changes such as noise anc, ca on or onebud off, separated by commas, got " + change)
    if (change !== "" && !runtimeIsPrivate()) return refuse("PODS_HARNESS_CHANGE needs XDG_RUNTIME_DIR beside XDG_STATE_HOME in the run's own directory, or the change could reach real AirPods")
    service = serviceComponent.createObject(harness)
    report()
    endTimer.start()
    if (change !== "") changeTimer.start()
  }

  Component {
    id: serviceComponent
    Service {}
  }

  Connections {
    target: harness.service
    function onDaemonReachableChanged() { harness.report() }
    function onConnectedChanged() { harness.report() }
    function onLastErrorChanged() { harness.report() }
    function onActionStatusChanged() { harness.report() }
    function onSchemaUnsupportedChanged() { harness.report() }
    function onNoiseModeChanged() { harness.report() }
    function onConversationalAwarenessChanged() { harness.report() }
    function onOneBudANCChanged() { harness.report() }
  }

  Timer {
    id: changeTimer
    interval: harness.changeDelayMs
    onTriggered: {
      var all = harness.changes()
      for (var at = 0; at < all.length; at++) {
        console.log("harness sent " + all[at])
        harness.send(all[at])
      }
    }
  }

  Timer {
    id: endTimer
    interval: harness.seconds() * harness.msPerSecond
    onTriggered: Qt.exit(0)
  }
}
