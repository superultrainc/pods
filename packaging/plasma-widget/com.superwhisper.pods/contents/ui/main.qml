pragma ComponentBehavior: Bound

import QtQuick
import org.kde.plasma.plasmoid
import org.kde.plasma.core as PlasmaCore
import org.kde.plasma.plasma5support as Plasma5Support
import org.kde.kirigami as Kirigami
import "PodsModel.js" as PodsModel

PlasmoidItem {
    id: root

    property bool daemonUp: false
    property var status: PodsModel.defaultStatus()
    // The change the popup already shows, held over polls until the daemon reports it.
    property var pending: null
    property string errorText: ""
    property string runningCommand: ""
    // Single slot: a newer change replaces the queued one, which is what a held key or a wheel produces.
    property string queuedCommand: ""

    readonly property var battery: PodsModel.panelBattery(status)
    readonly property string subtitle: PodsModel.subtitle(daemonUp, status)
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

    Plasmoid.icon: PodsModel.iconName(status)
    Plasmoid.status: {
        const name = PodsModel.plasmoidStatus(daemonUp, status)
        if (name === PodsModel.STATUS_PASSIVE) return PlasmaCore.Types.PassiveStatus
        if (name === PodsModel.STATUS_ATTENTION) return PlasmaCore.Types.NeedsAttentionStatus
        return PlasmaCore.Types.ActiveStatus
    }

    toolTipTextFormat: Text.PlainText
    toolTipMainText: daemonUp ? PodsModel.displayName(status) : PodsModel.DEFAULT_NAME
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
        if (mode === status.noiseMode || PodsModel.availableModes(status).indexOf(mode) < 0) return
        send(PodsModel.modeCommand(mode), "noiseMode", mode)
    }

    function cycleMode() {
        const next = PodsModel.nextMode(status)
        if (next !== PodsModel.NOISE_UNKNOWN) setMode(next)
    }

    function setAdaptive(level) {
        const snapped = PodsModel.snapAdaptive(level)
        if (snapped === status.adaptiveNoiseLevel) return
        send(PodsModel.adaptiveCommand(snapped), "adaptiveNoiseLevel", snapped)
    }

    function stepAdaptive(steps) {
        if (!status.connected || status.noiseMode !== PodsModel.NOISE_ADAPTIVE) return
        setAdaptive(PodsModel.stepAdaptive(status.adaptiveNoiseLevel, steps))
    }

    function setConversationAwareness(on) {
        send(PodsModel.switchCommand("conversational_awareness", on), "conversationalAwareness", on)
    }

    function setOneBudAnc(on) {
        send(PodsModel.switchCommand("one_bud_anc", on), "oneBudANC", on)
    }

    function setEarDetection(behavior) {
        send(PodsModel.earCommand(behavior), "earDetectionBehavior", behavior)
    }

    function applyStatus(exitCode, stdout) {
        const read = PodsModel.readStatus(exitCode, stdout)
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
            errorText = PodsModel.commandFailureText(exitCode, stderr)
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
