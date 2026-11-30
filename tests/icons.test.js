const root = new URL('../', import.meta.url);
// The Max fills 14 of 16 px in height; the wider buds fill the full width of their square.
const MAX_INK_SHARE = 14 / 16;
const EPSILON = 0.001;

Deno.test('symbolic icons share the QML paths and sit centered in square boxes', () => {
    const qml = Deno.readTextFileSync(new URL('AirPodsIcon.qml', root));
    // Sample input: readonly property var ink: isPro ? [0.25, 26.25, 37.5, 25.75].
    const ink = qml.split('readonly property var ink:')[1].split('\n\n')[0];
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

// Sample input: "m19.0472 41.6014c1.6961-.5435...zm18.0461.0339c-.0471...z"; every subpath closes, so each m is relative to the previous start.
function subpaths(path) {
    const parts = [];
    let x = 0;
    let y = 0;
    for (const part of path.split(/(?=m)/)) {
        const move = part.match(/^m(-?(?:\d*\.\d+|\d+)) ?(-?(?:\d*\.\d+|\d+))/);
        if (!move || !part.endsWith('z')) throw new Error(`Unexpected subpath: ${part.slice(0, 40)}`);
        x += Number(move[1]);
        y += Number(move[2]);
        parts.push({ x, y, body: part.slice(move[0].length) });
    }
    return parts;
}

// Index of each speaker-mesh cutout among the full outline's subpaths, in path order.
const MESH_CUTOUTS = { buds: [4, 6], pro: [2, 7] };

Deno.test('bar outlines are the full outlines minus their speaker-mesh cutouts', () => {
    const qml = Deno.readTextFileSync(new URL('AirPodsIcon.qml', root));
    for (const [model, cutouts] of Object.entries(MESH_CUTOUTS)) {
        // Sample input: readonly property string budsSmallPath: "m19.0472 41.6014...".
        const full = subpaths(qml.match(new RegExp(`property string ${model}Path: "([^"]+)"`))[1]);
        const small = subpaths(qml.match(new RegExp(`property string ${model}SmallPath: "([^"]+)"`))[1]);
        const kept = full.filter((part, index) => !cutouts.includes(index));
        if (small.length !== kept.length)
            throw new Error(`The ${model} small outline has ${small.length} subpaths, expected ${kept.length}`);
        for (const [index, part] of small.entries()) {
            const want = kept[index];
            if (part.body !== want.body || Math.abs(part.x - want.x) > EPSILON || Math.abs(part.y - want.y) > EPSILON)
                throw new Error(`The ${model} small outline subpath ${index} differs from the full outline`);
        }
    }
});
