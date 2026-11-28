pragma ComponentBehavior: Bound

import QtQuick
import org.kde.plasma.plasmoid
import org.kde.plasma.core as PlasmaCore
import org.kde.plasma.plasma5support as Plasma5Support
import org.kde.kirigami as Kirigami
import "Model.js" as Model
import "PodsModel.js" as PodsModel

PlasmoidItem {
    id: root

    property bool daemonUp: false
    property var status: Model.defaultStatus()
    // The change the popup already shows, held over polls until the daemon reports it.
    property var pending: null
    property string errorText: ""
    property string runningCommand: ""
    // Single slot: a newer change replaces the queued one, which is what a held key or a wheel produces.
    property string queuedCommand: ""

    readonly property var battery: PodsModel.panelBattery(Model, status)
    readonly property string subtitle: PodsModel.subtitle(Model, daemonUp, status)
    // The same bounds and default as contents/config/main.xml.
    readonly property int minPollSeconds: 1
    readonly property int maxPollSeconds: 60
    readonly property int defaultPollSeconds: 5
    // Re-clamped on read so a hand-edited config cannot poison the timer.
    readonly property int pollMs: Math.max(minPollSeconds,
        Math.min(maxPollSeconds, Plasmoid.configuration.pollSeconds || defaultPollSeconds)) * 1000
    readonly property int settleHoldMs: 4000
    readonly property int settlePollMs: 400
    readonly property int errorLifetimeMs: 5000

    Plasmoid.icon: PodsModel.iconName(Model, status)
    Plasmoid.status: {
        const name = PodsModel.plasmoidStatus(Model, daemonUp, status)
        if (name === PodsModel.STATUS_PASSIVE) return PlasmaCore.Types.PassiveStatus
        if (name === PodsModel.STATUS_ATTENTION) return PlasmaCore.Types.NeedsAttentionStatus
        return PlasmaCore.Types.ActiveStatus
    }

    toolTipTextFormat: Text.PlainText
    toolTipMainText: daemonUp ? PodsModel.displayName(Model, status) : Model.DEFAULT_NAME
    toolTipSubText: battery.text === "" ? subtitle : subtitle + ", " + battery.text

    switchWidth: Kirigami.Units.gridUnit * 12
    switchHeight: Kirigami.Units.gridUnit * 12

    compactRepresentation: CompactRepresentation { applet: root }
    fullRepresentation: FullRepresentation { applet: root }

    onExpandedChanged: if (expanded) refresh()

    function refresh() {
        runner.connectSource(PodsModel.STATUS_COMMAND)
    }

    function send(command, field, value) {
        if (command === "") return
        pending = { field: field, value: value }
        status = PodsModel.withField(status, field, value)
        settleTimer.restart()
        if (runningCommand !== "") {
            queuedCommand = command
            return
        }
        start(command)
    }

    function start(command) {
        runningCommand = command
        runner.connectSource(command)
    }

    function setMode(mode) {
        if (mode === status.noiseMode || PodsModel.availableModes(Model, status).indexOf(mode) < 0) return
        send(PodsModel.modeCommand(Model, mode), "noiseMode", mode)
    }

    function cycleMode() {
        const next = PodsModel.nextMode(Model, status)
        if (next !== Model.NOISE_UNKNOWN) setMode(next)
    }

    function setAdaptive(level) {
        const snapped = PodsModel.snapAdaptive(level)
        if (snapped === status.adaptiveNoiseLevel) return
        send(PodsModel.adaptiveCommand(Model, snapped), "adaptiveNoiseLevel", snapped)
    }

    function stepAdaptive(steps) {
        if (!status.connected || status.noiseMode !== Model.NOISE_ADAPTIVE) return
        setAdaptive(PodsModel.stepAdaptive(status.adaptiveNoiseLevel, steps))
    }

    function setConversationAwareness(on) {
        send(PodsModel.switchCommand(Model, "conversational_awareness", on), "conversationalAwareness", on)
    }

    function setOneBudAnc(on) {
        send(PodsModel.switchCommand(Model, "one_bud_anc", on), "oneBudANC", on)
    }

    function setEarDetection(behavior) {
        send(PodsModel.earCommand(Model, behavior), "earDetectionBehavior", behavior)
    }

    function applyStatus(exitCode, stdout) {
        const read = PodsModel.readStatus(Model, exitCode, stdout)
        const settled = PodsModel.settle(read.status, pending)
        daemonUp = read.daemonUp
        pending = settled.pending
        if (pending === null) settleTimer.stop()
        status = settled.status
    }

    function commandFinished(exitCode, stderr) {
        runningCommand = ""
        if (exitCode !== 0) {
            pending = null
            queuedCommand = ""
            settleTimer.stop()
            errorText = PodsModel.commandFailureText(Model, exitCode, stderr)
            errorTimer.restart()
            refresh()
            return
        }
        settlePoll.restart()
        if (queuedCommand !== "") {
            const next = queuedCommand
            queuedCommand = ""
            start(next)
        }
    }

    Plasma5Support.DataSource {
        id: runner
        engine: "executable"
        connectedSources: []
        onNewData: (source, data) => {
            disconnectSource(source)
            if (source === PodsModel.STATUS_COMMAND) root.applyStatus(data["exit code"], data["stdout"])
            else if (source === root.runningCommand) root.commandFinished(data["exit code"], data["stderr"])
        }
    }

    Timer {
        interval: root.pollMs
        running: true
        repeat: true
        triggeredOnStart: true
        onTriggered: root.refresh()
    }

    Timer {
        // A change that altered nothing leaves the daemon silent, so the hold has to end on its own.
        id: settleTimer
        interval: root.settleHoldMs
        onTriggered: {
            root.pending = null
            root.refresh()
        }
    }

    Timer {
        id: settlePoll
        interval: root.settlePollMs
        onTriggered: root.refresh()
    }

    Timer {
        id: errorTimer
        interval: root.errorLifetimeMs
        onTriggered: root.errorText = ""
    }
}
