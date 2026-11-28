import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Pango from 'gi://Pango';
import St from 'gi://St';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';
import {Slider} from 'resource:///org/gnome/shell/ui/slider.js';

const BUS_NAME = 'com.superwhisper.Pods';
const OBJECT_PATH = '/com/superwhisper/Pods';
const PODS = 'com.superwhisper.Pods1';
const PROPERTIES = 'org.freedesktop.DBus.Properties';
const REPLY_TIMEOUT_MS = 5000;
const SLIDER_DELAY_MS = 180;
const ERROR_CLEAR_MS = 5000;
const ADAPTIVE_STEP_PERCENT = 5;
const MAX_ERROR_CHARS = 140;
const ELIDED_ERROR_CHARS = 137;
const METER_WIDTH = 148;
const HEADSET_METER_WIDTH = 180;
const HEADSET_CHARGING_METER_WIDTH = 112;
const LOW_BATTERY_PERCENT = 20;
const FULL_OPACITY = 255;
const PANEL_DIM_OPACITY = 150;
const HEADER_DIM_OPACITY = 120;
const ADAPTIVE_MODE = 3;
const MODES = [
    ['Off', 'off', 'supports_noise_off', 0],
    ['Transparency', 'transparency', 'supports_noise_control', 2],
    ['Adaptive', 'adaptive', 'supports_adaptive', ADAPTIVE_MODE],
    ['Noise Cancellation', 'anc', 'supports_noise_control', 1],
];
const BATTERIES = [
    ['left', 'Left'],
    ['right', 'Right'],
    ['case', 'Case'],
    ['headset', 'Headphones'],
];
const EAR_MODES = [
    ['Pause when one is out', 'one'],
    ['Pause when both are out', 'both'],
    ['Never pause', 'off'],
];
const LID_LABELS = ['Open', 'Closed'];
const DEFAULT_NAME = 'AirPods';
const DAEMON_DOWN_TEXT = 'Pods is not running';
const DAEMON_DOWN_GUIDANCE = 'Start the pods daemon to see battery and listening controls.';
const REFUSED_TEXT = 'Pods refused the change.';

function vbox(props = {}) {
    return new St.BoxLayout({
        layout_manager: new Clutter.BoxLayout({orientation: Clutter.Orientation.VERTICAL}),
        ...props,
    });
}

function wrappedLabel(props) {
    const label = new St.Label(props);
    label.clutter_text.line_wrap = true;
    label.clutter_text.ellipsize = Pango.EllipsizeMode.NONE;
    return label;
}

function podMeta(key, cell, lidState) {
    if (key === 'case')
        return LID_LABELS[lidState] ?? (cell?.charging ? 'Charging' : '');
    if (cell?.charging)
        return 'Charging';
    if (cell?.in_ear)
        return 'In ear';
    return '';
}

function isLow(cell) {
    return cell.level <= LOW_BATTERY_PERCENT && !cell.charging;
}

function setClass(actor, name, on) {
    if (on)
        actor.add_style_class_name(name);
    else
        actor.remove_style_class_name(name);
}

// The native slider is continuous; every surface steps the adaptive level by 5.
function snapPercent(fraction) {
    const percent = Math.round(fraction * 100 / ADAPTIVE_STEP_PERCENT) * ADAPTIVE_STEP_PERCENT;
    return Math.max(0, Math.min(100, percent));
}

// Sample input: "These AirPods do not support that.\nValues: off, anc" after the remote prefix is stripped.
function oneSentence(text) {
    const value = String(text || '').split('\n')[0].replace(/\s+/g, ' ').trim();
    if (value.length === 0)
        return REFUSED_TEXT;
    return value.length > MAX_ERROR_CHARS ? `${value.substring(0, ELIDED_ERROR_CHARS)}…` : value;
}

function subtitleFor(state) {
    if (!state.connected)
        return 'Not connected';
    const mode = MODES.find(entry => entry[3] === state.noise_mode);
    return state.supports_noise_control && mode ? mode[0] : 'Connected';
}

export default class PodsExtension extends Extension {
    enable() {
        this._signals = [];
        this._indicator = new PanelMenu.Button(0, 'Pods');
        this._indicator.menu.box.add_style_class_name('pods-menu');
        this._indicator.hide();
        this._icons = {};
        for (const variant of ['buds', 'pro', 'max'])
            this._icons[variant] = new Gio.FileIcon({file: this.dir.get_child(`pods-${variant}-symbolic.svg`)});
        this._panelIcon = new St.Icon({style_class: 'system-status-icon pods-panel-icon', gicon: this._icons.buds});
        this._percentage = new St.Label({style_class: 'pods-panel-label', y_align: Clutter.ActorAlign.CENTER});
        const panelBox = new St.BoxLayout({style_class: 'pods-panel'});
        panelBox.add_child(this._panelIcon);
        panelBox.add_child(this._percentage);
        this._indicator.add_child(panelBox);
        this._buildMenu();
        this._connect(this._device, 'style-changed', () => {
            if (this._status)
                this._render(this._status);
        });
        Main.panel.addToStatusArea(this.uuid, this._indicator);

        this._watch = Gio.bus_watch_name(Gio.BusType.SESSION, BUS_NAME, Gio.BusNameWatcherFlags.NONE,
            (bus, _name, owner) => this._appeared(bus, owner), () => this._vanished());
    }

    disable() {
        Gio.bus_unwatch_name(this._watch);
        this._watch = 0;
        this._clearOwner();
        this._clearError();
        this._rendering = false;
        for (const [actor, id] of this._signals)
            actor.disconnect(id);
        this._signals = null;
        this._indicator.destroy();
        this._indicator = null;
        this._icons = null;
        this._switches = null;
        this._batteries = null;
        this._modes = null;
        this._panelIcon = null;
        this._percentage = null;
        this._headerIcon = null;
        this._device = null;
        this._connection = null;
        this._errorRow = null;
        this._errorLabel = null;
        this._downRow = null;
        this._batterySection = null;
        this._batterySep = null;
        this._modeHeader = null;
        this._adaptiveRow = null;
        this._adaptivePercent = null;
        this._slider = null;
        this._switchSep = null;
        this._earSep = null;
        this._earItem = null;
        this._earValue = null;
        this._earChoices = null;
    }

    _connect(actor, signal, callback) {
        this._signals.push([actor, actor.connect(signal, callback)]);
    }

    _row(child, styleClass = 'pods-item') {
        const row = new PopupMenu.PopupBaseMenuItem({
            activate: false,
            can_focus: false,
            hover: false,
            style_class: styleClass,
        });
        child.x_expand = true;
        row.add_child(child);
        this._indicator.menu.addMenuItem(row);
        return row;
    }

    _separator() {
        const sep = new PopupMenu.PopupSeparatorMenuItem();
        sep.add_style_class_name('pods-separator');
        this._indicator.menu.addMenuItem(sep);
        return sep;
    }

    _buildMenu() {
        const header = new St.BoxLayout({style_class: 'pods-header'});
        this._headerIcon = new St.Icon({icon_size: 36, style_class: 'pods-hero-icon', gicon: this._icons.buds});
        this._device = new St.Label({style_class: 'pods-device'});
        this._connection = new St.Label({style_class: 'pods-subtitle'});
        const details = vbox({
            style_class: 'pods-header-text',
            x_expand: true,
            y_align: Clutter.ActorAlign.CENTER,
        });
        details.add_child(this._device);
        details.add_child(this._connection);
        header.add_child(this._headerIcon);
        header.add_child(details);
        this._row(header, 'pods-header-row');

        this._errorLabel = wrappedLabel({style_class: 'pods-error'});
        this._errorRow = this._row(this._errorLabel, 'pods-message-row');
        this._errorRow.hide();
        this._downRow = this._row(wrappedLabel({text: DAEMON_DOWN_GUIDANCE, style_class: 'pods-guidance'}),
            'pods-message-row');
        this._downRow.hide();

        this._buildBatteries();
        this._buildModes();
        this._switchSep = this._separator();
        this._switches = [
            this._switch('Conversation Awareness', 'Lower the volume when you start talking',
                'conversational_awareness', 'supports_conversational_awareness',
                enabled => this._set('SetConversationalAwareness', '(b)', enabled)),
            this._switch('One-Bud ANC', 'Keep noise cancellation on with one pod in',
                'one_bud_anc_mode', 'supports_one_bud_anc',
                enabled => this._set('SetOneBudAnc', '(b)', enabled)),
        ];
        this._earSep = this._separator();
        this._buildEarDetection();
    }

    _buildBatteries() {
        const batteryBox = vbox({style_class: 'pods-section'});
        batteryBox.add_child(new St.Label({text: 'Battery', style_class: 'pods-section-title'}));
        this._batteries = BATTERIES.map(([key, label]) => {
            const line = new St.BoxLayout({style_class: 'pods-battery-row', y_align: Clutter.ActorAlign.CENTER});
            const name = new St.Label({
                text: label,
                style_class: key === 'headset' ? 'pods-battery-label pods-battery-wide' : 'pods-battery-label',
                y_align: Clutter.ActorAlign.CENTER,
            });
            const fill = new St.Bin({style_class: 'pods-meter-fill'});
            const track = new St.BoxLayout({
                style_class: 'pods-meter-track',
                x_align: Clutter.ActorAlign.START,
                y_align: Clutter.ActorAlign.CENTER,
            });
            track.add_child(fill);
            const percent = new St.Label({style_class: 'pods-battery-pct', y_align: Clutter.ActorAlign.CENTER});
            const meta = new St.Label({style_class: 'pods-battery-meta', y_align: Clutter.ActorAlign.CENTER});
            line.add_child(name);
            line.add_child(track);
            line.add_child(percent);
            line.add_child(meta);
            batteryBox.add_child(line);
            return {key, line, track, fill, percent, meta};
        });
        this._batterySection = this._row(batteryBox, 'pods-section-row');
        this._batterySep = this._separator();
    }

    _buildModes() {
        const modeHeading = new St.Label({text: 'Listening mode', style_class: 'pods-section-title'});
        this._modeHeader = this._row(modeHeading, 'pods-section-head-row');
        this._modes = MODES.map(([label, word, capability, value]) => {
            const content = new St.BoxLayout({style_class: 'pods-mode-content', x_expand: true});
            const text = new St.Label({
                text: label,
                style_class: 'pods-mode-label',
                x_expand: true,
                y_align: Clutter.ActorAlign.CENTER,
            });
            const check = new St.Icon({
                icon_name: 'object-select-symbolic',
                style_class: 'pods-check',
                y_align: Clutter.ActorAlign.CENTER,
            });
            content.add_child(text);
            content.add_child(check);
            const button = new St.Button({
                child: content,
                style_class: 'pods-row-button',
                accessible_name: label,
                toggle_mode: true,
                can_focus: true,
                x_expand: true,
            });
            // Toggle mode flips checked before clicked; a mode row is a radio, so it stays checked.
            this._connect(button, 'clicked', () => {
                button.checked = true;
                this._set('SetNoiseMode', '(s)', word);
            });
            const row = this._row(button, 'pods-compact-row');
            if (value === ADAPTIVE_MODE)
                this._buildAdaptive();
            return {row, button, text, check, capability, value};
        });
    }

    _buildAdaptive() {
        const adaptive = vbox({style_class: 'pods-adaptive-box'});
        const adaptiveHead = new St.BoxLayout({style_class: 'pods-adaptive-head'});
        adaptiveHead.add_child(new St.Label({
            text: 'Adaptive noise',
            style_class: 'pods-adaptive-title',
            x_expand: true,
            y_align: Clutter.ActorAlign.CENTER,
        }));
        this._adaptivePercent = new St.Label({
            style_class: 'pods-adaptive-pct',
            y_align: Clutter.ActorAlign.CENTER,
        });
        adaptiveHead.add_child(this._adaptivePercent);
        this._slider = new Slider(0);
        this._slider.accessible_name = 'Adaptive noise';
        this._connect(this._slider, 'drag-begin', () => {
            this._dragging = true;
            this._cancelSlider();
        });
        this._connect(this._slider, 'drag-end', () => {
            this._dragging = false;
            this._sendSlider();
        });
        this._connect(this._slider, 'notify::value', () => {
            this._showSlider();
            if (this._rendering || this._dragging)
                return;
            this._cancelSlider();
            this._sliderTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, SLIDER_DELAY_MS, () => {
                this._sliderTimer = 0;
                this._sendSlider();
                return GLib.SOURCE_REMOVE;
            });
        });
        adaptive.add_child(adaptiveHead);
        adaptive.add_child(this._slider);
        this._adaptiveRow = this._row(adaptive, 'pods-adaptive-row');
    }

    _buildEarDetection() {
        this._earItem = new PopupMenu.PopupSubMenuMenuItem('Ear detection');
        this._earItem.add_style_class_name('pods-ear-item');
        this._earValue = new St.Label({style_class: 'pods-ear-value', y_align: Clutter.ActorAlign.CENTER});
        // The expand triangle is the last child; the value sits just before it, right-aligned.
        this._earItem.insert_child_at_index(this._earValue, this._earItem.get_n_children() - 1);
        this._earChoices = EAR_MODES.map(([label, word]) => {
            const item = new PopupMenu.PopupMenuItem(label);
            this._connect(item, 'activate', () => this._set('SetEarDetection', '(s)', word));
            this._earItem.menu.addMenuItem(item);
            return item;
        });
        this._indicator.menu.addMenuItem(this._earItem);
    }

    _switch(title, caption, key, capability, action) {
        const box = new St.BoxLayout({style_class: 'pods-toggle-content', x_expand: true});
        const labels = vbox({style_class: 'pods-toggle-labels', x_expand: true, y_align: Clutter.ActorAlign.CENTER});
        labels.add_child(new St.Label({text: title, style_class: 'pods-toggle-title'}));
        labels.add_child(new St.Label({text: caption, style_class: 'pods-toggle-caption'}));
        const toggle = new PopupMenu.Switch(false);
        toggle.y_align = Clutter.ActorAlign.CENTER;
        box.add_child(labels);
        box.add_child(toggle);
        const button = new St.Button({
            child: box,
            style_class: 'pods-row-button pods-toggle-button',
            accessible_name: title,
            toggle_mode: true,
            can_focus: true,
            x_expand: true,
        });
        this._connect(button, 'clicked', () => {
            const next = !toggle.state;
            toggle.state = next;
            button.checked = next;
            action(next);
        });
        const row = this._row(button, 'pods-compact-row');
        return {row, button, toggle, key, capability};
    }

    _cancelSlider() {
        if (this._sliderTimer)
            GLib.source_remove(this._sliderTimer);
        this._sliderTimer = 0;
    }

    _showSlider() {
        this._adaptivePercent.text = `${snapPercent(this._slider.value)}%`;
    }

    _sendSlider() {
        if (this._adaptiveRow.visible)
            this._set('SetAdaptiveLevel', '(y)', snapPercent(this._slider.value));
    }

    _showError(message) {
        this._clearError();
        this._errorLabel.text = oneSentence(message);
        this._errorRow.show();
        this._errorTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, ERROR_CLEAR_MS, () => {
            this._errorTimer = 0;
            this._errorRow.hide();
            return GLib.SOURCE_REMOVE;
        });
    }

    _clearError() {
        if (this._errorTimer)
            GLib.source_remove(this._errorTimer);
        this._errorTimer = 0;
        this._errorRow?.hide();
    }

    _clearOwner() {
        this._cancelSlider();
        this._dragging = false;
        this._status = null;
        this._owner?.cancellable.cancel();
        if (this._owner)
            this._owner.bus.signal_unsubscribe(this._owner.signal);
        this._owner = null;
        this._indicator.menu.close();
        this._indicator.hide();
    }

    _vanished() {
        this._clearOwner();
        this._clearError();
        this._showDaemonDown();
    }

    _appeared(bus, name) {
        this._clearOwner();
        const owner = {bus, name, cancellable: new Gio.Cancellable(), changed: false};
        this._owner = owner;
        owner.signal = bus.signal_subscribe(name, PROPERTIES, 'PropertiesChanged', OBJECT_PATH,
            PODS, Gio.DBusSignalFlags.NONE, (_bus, _sender, _path, _interface, _signal, parameters) => {
                if (this._owner !== owner)
                    return;
                const [, changed] = parameters.deepUnpack();
                if (changed.StatusJson) {
                    owner.changed = true;
                    this._accept(changed.StatusJson.unpack());
                }
            });
        this._call(PROPERTIES, 'Get', new GLib.Variant('(ss)', [PODS, 'StatusJson']), reply => {
            if (!owner.changed)
                this._accept(reply.get_child_value(0).get_variant().unpack());
        });
    }

    _call(iface, method, parameters, onReply) {
        const owner = this._owner;
        if (!owner)
            return;
        owner.bus.call(owner.name, OBJECT_PATH, iface, method, parameters, null, Gio.DBusCallFlags.NONE,
            REPLY_TIMEOUT_MS, owner.cancellable, (bus, result) => {
                try {
                    const reply = bus.call_finish(result);
                    if (this._owner === owner)
                        onReply?.(reply);
                } catch (error) {
                    if (this._owner === owner) {
                        console.error(`Pods: ${method}: ${error.message}`);
                        if (iface === PODS)
                            this._refused(error);
                    }
                }
            });
    }

    _refused(error) {
        Gio.DBusError.strip_remote_error(error);
        this._showError(error.message);
        if (this._status)
            this._render(this._status);
    }

    _set(method, signature, value) {
        this._call(PODS, method, new GLib.Variant(signature, [value]));
    }

    // Sample input: {"schema_version":1,"connected":false,"case":{"available":true,"level":64,"charging":false}}.
    _accept(json) {
        try {
            const state = JSON.parse(json);
            if (state?.schema_version !== 1)
                throw new Error('unsupported status schema');
            this._status = state;
            this._render(state);
        } catch (error) {
            console.error(`Pods: invalid status: ${error.message}`);
            this._status = null;
            this._indicator.menu.close();
            this._indicator.hide();
        }
    }

    _meterFillStyle() {
        const node = this._device?.peek_theme_node?.();
        const fg = node?.get_foreground_color?.();
        return fg ? `background-color: rgba(${fg.red}, ${fg.green}, ${fg.blue}, 0.88);` : null;
    }

    _showDaemonDown() {
        this._indicator.show();
        this._panelIcon.opacity = PANEL_DIM_OPACITY;
        this._headerIcon.opacity = HEADER_DIM_OPACITY;
        this._percentage.visible = false;
        this._device.text = DEFAULT_NAME;
        this._connection.text = DAEMON_DOWN_TEXT;
        this._downRow.show();
        this._renderRows({}, false);
    }

    _render(state) {
        const available = BATTERIES.some(([key]) => state[key]?.available);
        this._indicator.visible = state.connected || available;
        if (!this._indicator.visible) {
            this._indicator.menu.close();
            return;
        }
        this._downRow.hide();
        const variant = state.is_headset ? 'max' : state.is_pro_series ? 'pro' : 'buds';
        this._panelIcon.gicon = this._headerIcon.gicon = this._icons[variant];
        this._panelIcon.opacity = state.connected ? FULL_OPACITY : PANEL_DIM_OPACITY;
        this._headerIcon.opacity = state.connected ? FULL_OPACITY : HEADER_DIM_OPACITY;
        const buds = (state.is_headset ? [state.headset] : [state.left, state.right])
            .filter(cell => cell?.available);
        this._percentage.visible = buds.length > 0;
        this._percentage.text = buds.length > 0 ? `${Math.min(...buds.map(cell => cell.level))}%` : '';
        this._percentage.opacity = state.connected ? FULL_OPACITY : PANEL_DIM_OPACITY;
        setClass(this._percentage, 'pods-low', buds.some(isLow));
        this._device.text = state.model_name || state.device_name || DEFAULT_NAME;
        this._connection.text = subtitleFor(state);
        this._renderRows(state, available);
    }

    _renderBatteries(state, available) {
        this._batterySection.visible = available;
        const fillStyle = this._meterFillStyle();
        for (const {key, line, track, fill, percent, meta} of this._batteries) {
            const cell = state[key];
            const show = state.is_headset ? key === 'headset' && !!cell?.available : key !== 'headset' && !!cell?.available;
            line.visible = show;
            if (!show)
                continue;
            const level = Math.max(0, Math.min(100, cell.level));
            const metaText = podMeta(key, cell, state.lid_state);
            const showMeta = key !== 'headset' || metaText.length > 0;
            const width = key === 'headset'
                ? (showMeta ? HEADSET_CHARGING_METER_WIDTH : HEADSET_METER_WIDTH)
                : METER_WIDTH;
            percent.text = `${level}%`;
            track.width = width;
            fill.width = Math.round(width * level / 100);
            const low = isLow(cell);
            setClass(fill, 'pods-meter-low', low);
            setClass(percent, 'pods-low', low);
            fill.style = low ? null : fillStyle;
            meta.visible = showMeta;
            meta.text = metaText;
        }
    }

    _renderRows(state, available) {
        this._renderBatteries(state, available);
        let anyMode = false;
        for (const {row, button, text, check, capability, value} of this._modes) {
            const show = !!(state.connected && state.supports_noise_control && state[capability]);
            row.visible = show;
            if (show)
                anyMode = true;
            const active = state.noise_mode === value;
            check.visible = active;
            button.checked = active;
            setClass(text, 'pods-mode-active', active);
        }
        this._modeHeader.visible = anyMode;
        this._adaptiveRow.visible = !!(state.connected && state.supports_adaptive && state.noise_mode === ADAPTIVE_MODE);
        if (!this._adaptiveRow.visible)
            this._cancelSlider();
        if (this._adaptiveRow.visible && !this._dragging && !this._sliderTimer) {
            this._rendering = true;
            this._slider.value = state.adaptive_noise_level / 100;
            this._showSlider();
            this._rendering = false;
        }

        let anySwitch = false;
        for (const {row, button, toggle, key, capability} of this._switches) {
            const show = !!(state.connected && state[capability]);
            row.visible = show;
            if (show) {
                anySwitch = true;
                toggle.state = !!state[key];
                button.checked = toggle.state;
            }
        }

        const showEar = !!(state.connected && state.model_int > 0);
        this._earItem.visible = showEar;
        if (showEar) {
            const behavior = state.ear_detection_behavior;
            this._earValue.text = EAR_MODES[behavior]?.[0] ?? 'Unknown';
            this._earChoices.forEach((item, index) => item.setOrnament(index === behavior
                ? PopupMenu.Ornament.CHECK
                : PopupMenu.Ornament.NONE));
        } else {
            this._earItem.menu.close();
        }

        this._batterySep.visible = available && (anyMode || anySwitch || showEar);
        this._switchSep.visible = anyMode && anySwitch;
        this._earSep.visible = (anyMode || anySwitch) && showEar;
    }
}
