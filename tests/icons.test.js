const root = new URL('../', import.meta.url);
// The Max fills 14 of 16 px in height; the wider buds fill the full width of their square.
const MAX_INK_SHARE = 14 / 16;
const EPSILON = 0.001;

Deno.test('symbolic icons share the QML paths and sit centered in square boxes', () => {
    const qml = Deno.readTextFileSync(new URL('AirPodsIcon.qml', root));
    // Sample input: readonly property var ink: isPro ? [0.25, 26.25, 37.5, 25.75].
    const ink = qml.split('readonly property var ink:')[1].split('readonly property real fit:')[0];
    const frames = [...ink.matchAll(/\[([\d., ]+)\]/g)];
    for (const [index, model] of ['pro', 'max', 'buds'].entries()) {
        const svg = Deno.readTextFileSync(new URL(`packaging/icons/pods-${model}-symbolic.svg`, root));
        // Sample input: readonly property string proPath: "m12.8732 39.9868...".
        const path = qml.match(new RegExp(`property string ${model}Path: "([^"]+)"`))[1];
        if (
            !svg.includes('width="16" height="16"') ||
            !svg.includes('<style id="current-color-scheme">.ColorScheme-Text { color: #2e3436; }</style>') ||
            !svg.includes(`<path class="ColorScheme-Text" fill="currentColor" d="${path}"/>`)
        )
            throw new Error(`The ${model} SVG path differs from AirPodsIcon.qml`);
        const [x, y, width, height] = frames[index][1].split(',').map(Number);
        // Sample input: viewBox="0.25 20.375 37.5 37.5".
        const [boxX, boxY, boxWidth, boxHeight] = svg.match(/viewBox="([^"]+)"/)[1].split(' ').map(Number);
        const side = model === 'max' ? height / MAX_INK_SHARE : Math.max(width, height);
        const checks = [
            [boxWidth, boxHeight, 'square'],
            [boxWidth, side, 'side'],
            [boxX + boxWidth / 2, x + width / 2, 'horizontal center'],
            [boxY + boxHeight / 2, y + height / 2, 'vertical center'],
        ];
        for (const [actual, expected, what] of checks) {
            if (Math.abs(actual - expected) > EPSILON)
                throw new Error(`The ${model} SVG box ${what} is ${actual}, expected ${expected}`);
        }
    }
});
