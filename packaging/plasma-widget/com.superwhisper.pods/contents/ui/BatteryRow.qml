import QtQuick
import QtQuick.Layouts
import org.kde.plasma.components as PlasmaComponents3
import org.kde.kirigami as Kirigami

RowLayout {
    id: row

    // One entry of PodsModel.batteryRows: label, level, text, fraction, meta, low.
    required property var entry
    property real labelWidth: Kirigami.Units.gridUnit * 5
    property real metaWidth: Kirigami.Units.gridUnit * 4

    spacing: Kirigami.Units.largeSpacing
    Accessible.role: Accessible.ProgressBar
    Accessible.name: entry.label + " " + entry.text + (entry.meta === "" ? "" : ", " + entry.meta)

    PlasmaComponents3.Label {
        Layout.preferredWidth: row.labelWidth
        text: row.entry.label
        textFormat: Text.PlainText
        elide: Text.ElideRight
    }

    Item {
        Layout.fillWidth: true
        Layout.preferredHeight: Math.round(Kirigami.Units.smallSpacing * 1.5)

        Rectangle {
            anchors.fill: parent
            radius: height / 2
            color: Kirigami.Theme.textColor
            opacity: 0.15
        }

        Rectangle {
            width: Math.round(parent.width * row.entry.fraction)
            height: parent.height
            radius: height / 2
            color: row.entry.low ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.highlightColor
        }
    }

    PlasmaComponents3.Label {
        Layout.preferredWidth: percentMetrics.advanceWidth
        horizontalAlignment: Text.AlignRight
        text: row.entry.text
        textFormat: Text.PlainText
        font.features: { "tnum": 1 }
        color: row.entry.low ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.textColor

        TextMetrics {
            id: percentMetrics
            font.features: { "tnum": 1 }
            text: "100%"
        }
    }

    PlasmaComponents3.Label {
        Layout.preferredWidth: row.metaWidth
        horizontalAlignment: Text.AlignRight
        text: row.entry.meta
        textFormat: Text.PlainText
        elide: Text.ElideRight
        opacity: 0.7
    }
}
