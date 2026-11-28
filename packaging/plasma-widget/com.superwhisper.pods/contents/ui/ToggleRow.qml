import QtQuick
import QtQuick.Layouts
import org.kde.plasma.components as PlasmaComponents3
import org.kde.kirigami as Kirigami

RowLayout {
    id: row

    required property string title
    required property string caption
    required property bool active
    signal toggled(bool enabled)

    spacing: Kirigami.Units.largeSpacing

    ColumnLayout {
        Layout.fillWidth: true
        spacing: 0

        PlasmaComponents3.Label {
            Layout.fillWidth: true
            text: row.title
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
        }

        PlasmaComponents3.Label {
            Layout.fillWidth: true
            text: row.caption
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            font: Kirigami.Theme.smallFont
            opacity: 0.7
        }
    }

    PlasmaComponents3.Switch {
        id: toggle
        Layout.alignment: Qt.AlignVCenter
        checked: row.active
        Accessible.name: row.title
        Accessible.description: row.caption
        onToggled: {
            row.toggled(checked)
            // The click broke the binding; the optimistic state already holds the new value.
            checked = Qt.binding(() => row.active)
        }
    }
}
