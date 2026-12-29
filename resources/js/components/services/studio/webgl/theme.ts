/** The renderers' colours, read from the OpenOxide CSS tokens in effect on the diagram's container. */
export type Rgba = [number, number, number, number];

export interface Theme {
    canvas: Rgba;
    card: Rgba;
    header: Rgba;
    text: Rgba;
    /** Names of columns that are not keys. */
    soft: Rgba;
    muted: Rgba;
    border: Rgba;
    divider: Rgba;
    sheen: Rgba;
    dots: Rgba;
    wire: Rgba;
    wireDim: Rgba;
    focus: Rgba;
    pk: Rgba;
    fk: Rgba;
    /** Syntax colours of column types: the families, then brackets and sizes. */
    types: Rgba[];
    accents: Rgba[];
    dark: boolean;
    mono: string;
    sans: string;
}

const TYPES = ['string', 'number', 'boolean', 'temporal', 'structured', 'punctuation', 'parameter'];

const ACCENTS = [
    'var(--st-success-solid)',
    'var(--st-info-solid)',
    'var(--st-warning-solid)',
    'var(--erd-type-structured)',
    'var(--erd-type-boolean)',
    'var(--st-danger-solid)',
    'var(--erd-type-string)',
    'var(--st-neutral-solid)',
];

export function readTheme(host: Element): Theme {
    const probe = document.createElement('span');
    probe.className = 'font-mono';
    host.append(probe);
    // Tokens can be any CSS colour, so a pixel is painted and read back.
    const pixel = document.createElement('canvas').getContext('2d', { willReadFrequently: true })!;
    const read = (value: string): Rgba => {
        probe.style.color = value;
        pixel.clearRect(0, 0, 1, 1);
        pixel.fillStyle = getComputedStyle(probe).color;
        pixel.fillRect(0, 0, 1, 1);
        const [r, g, b, a] = pixel.getImageData(0, 0, 1, 1).data;
        return [r / 255, g / 255, b / 255, a / 255];
    };
    const mix = (percent: string, of: string, over: string) => `color-mix(in oklab, ${of} ${percent}, ${over})`;
    const foreground = (percent: number, over: string) => mix(`${percent}%`, 'var(--foreground)', over);
    const wire = (amount: string) => mix(`var(${amount})`, 'var(--muted-foreground)', 'var(--erd-canvas)');
    const canvas = read('var(--erd-canvas)');
    const theme: Theme = {
        canvas,
        card: read('var(--erd-card)'),
        header: read('var(--erd-header)'),
        text: read('var(--foreground)'),
        soft: read(foreground(80, 'var(--erd-card)')),
        muted: read('var(--muted-foreground)'),
        border: read(foreground(20, 'var(--erd-card)')),
        divider: read(foreground(12, 'var(--erd-header)')),
        sheen: read('var(--erd-sheen)'),
        dots: read(foreground(16, 'transparent')),
        wire: read(wire('--erd-rest-mix')),
        wireDim: read(wire('--erd-dim-mix')),
        focus: read('var(--info)'),
        pk: read('var(--erd-pk)'),
        fk: read('var(--info)'),
        types: TYPES.map((family) => read(`var(--erd-type-${family})`)),
        accents: ACCENTS.map(read),
        dark: canvas[0] + canvas[1] + canvas[2] < 1.5,
        mono: getComputedStyle(probe).fontFamily || 'monospace',
        sans: getComputedStyle(host).fontFamily || 'sans-serif',
    };
    probe.remove();
    return theme;
}

export const css = ([r, g, b]: Rgba, alpha = 1) =>
    `rgb(${Math.round(r * 255)} ${Math.round(g * 255)} ${Math.round(b * 255)} / ${alpha})`;

export const blend = (a: Rgba, b: Rgba, amount: number): Rgba => [
    a[0] + (b[0] - a[0]) * amount,
    a[1] + (b[1] - a[1]) * amount,
    a[2] + (b[2] - a[2]) * amount,
    1,
];
