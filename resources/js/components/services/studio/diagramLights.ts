/**
 * The lights running through lines that stand out, from the foreign key to the key it refers to. Each is the line
 * itself, as wide and with the same dashes, lit by a gradient that travels with its tip: so it fills the wire and
 * never spills over it. All of them are painted by one loop onto one canvas above the diagram, so a moving light
 * never makes the cards or lines under it paint again.
 */
import { dashesWithin } from './diagramDashes';
import { RING } from './diagramLayout';
import type { Point } from './diagramRouting';

/** How far apart the lights on one line are, how long one takes to cover that, and how far its tail trails. */
const LIGHT_GAP = 340;
const LIGHT_MS = 1900;
const LIGHT_TAIL = 170;
/** How much they quicken and ease off within each of those, all of them together: 0 is an even pace. */
const LIGHT_SURGE = 0.35;
/** Between these zooms they scale with the canvas; past them they keep their length and pace on screen. */
const LIGHT_ZOOM = [0.5, 1.25];
/** The same floor as for widths in the stylesheet, under which everything shrinks with the canvas again. */
const ZOOM_FLOOR = 0.22;
const FADE_IN_DELAY = 280;
const FADE_IN_MS = 400;
const FADE_OUT_MS = 240;

export interface Light {
    d: string;
    length: number;
    dashed: boolean;
    /** Where this line's lights give way to the line that carries them on. */
    until: number;
    /** A single light up the line, taking this long. */
    once: number | undefined;
    /** The line's width, in screen pixels. */
    width: number;
    /** The rings at its ends, which the light passes behind. */
    rings: Point[];
}

interface Beam extends Light {
    path: Path2D;
    measure: SVGPathElement;
    start: number;
    end: Point;
    next: Point;
    began: number;
    /** When it started fading out, or 0 while on. */
    left: number;
}

/** A line's lights, while it has them. */
export interface Lit {
    /** Changes what can change without the lights starting over. */
    set: (next: Pick<Light, 'width' | 'until'>) => void;
    /** Fades them out, or brings back ones still fading. */
    fade: (out: boolean) => void;
    remove: () => void;
}

type Rgb = [number, number, number];

export function createLightLayer(transform: () => [number, number, number]) {
    const beams = new Set<Beam>();
    let canvas: HTMLCanvasElement | null = null;
    let resize: ResizeObserver | null = null;
    let width = 0;
    let height = 0;
    let frame = 0;
    let colors: { light: Rgb; beam: Rgb } | null = null;
    // The theme is set on the page's root; lines lit across a change take the new colors.
    let theme: MutationObserver | null = null;

    const readColors = (element: Element) => {
        const probe = document.createElement('canvas').getContext('2d', { willReadFrequently: true })!;
        const style = getComputedStyle(element);
        const rgb = (name: string): Rgb => {
            probe.clearRect(0, 0, 1, 1);
            probe.fillStyle = style.getPropertyValue(name).trim();
            probe.fillRect(0, 0, 1, 1);
            const [r, g, b] = probe.getImageData(0, 0, 1, 1).data;
            return [r, g, b];
        };
        return { light: rgb('--erd-light'), beam: rgb('--info') };
    };

    const draw = (now: number) => {
        frame = 0;
        const context = canvas?.getContext('2d');
        if (!canvas || !context) return;
        context.setTransform(1, 0, 0, 1, 0, 0);
        context.clearRect(0, 0, canvas.width, canvas.height);
        // A hidden canvas has no size, and nothing to paint until it has one again.
        if (!width || !height || !beams.size) return;
        colors ??= readColors(canvas);
        const [x, y, scaled] = transform();
        const ratio = window.devicePixelRatio || 1;
        context.setTransform(ratio * scaled, 0, 0, ratio * scaled, ratio * x, ratio * y);
        context.lineCap = 'round';
        context.lineJoin = 'round';
        const zoom = Math.max(scaled, ZOOM_FLOOR);
        const scale = Math.min(Math.max(zoom, LIGHT_ZOOM[0]), LIGHT_ZOOM[1]) / zoom;
        // Rounded as `--erd-zoom` is, for the dashes to match.
        const unit = 1 / Math.max(Math.round(zoom * 50) / 50, ZOOM_FLOOR);
        const tail = LIGHT_TAIL * scale;
        const view = {
            left: -x / scaled,
            top: -y / scaled,
            right: (width - x) / scaled,
            bottom: (height - y) / scaled,
        };
        const color = ([r, g, b]: Rgb, alpha: number) => `rgba(${r},${g},${b},${alpha})`;
        let running = false;

        for (const beam of beams) {
            const passed = beam.once ? Math.min(1, Math.max(0, now - beam.began) / beam.once) : 0;
            const fadeIn = beam.once ? 1 : Math.min(1, Math.max(0, now - beam.began - FADE_IN_DELAY) / FADE_IN_MS);
            const fadeOut = beam.left ? Math.max(0, 1 - (now - beam.left) / FADE_OUT_MS) : 1;
            if (passed >= 1 || !fadeOut) continue;
            running = true;
            if (!fadeIn) continue;
            context.globalAlpha = fadeIn * fadeOut;
            context.lineWidth = beam.width * unit;
            const beat = beam.once ? passed : (now / LIGHT_MS) % 1;
            const moved = beat - (LIGHT_SURGE * Math.sin(2 * Math.PI * beat)) / (2 * Math.PI);
            const { start, end, next, until } = beam;
            // As many as fit zoomed all the way in, and one for the tail still running out at the parent's end.
            const count = beam.once ? 1 : Math.ceil(beam.length / (LIGHT_GAP * 0.6)) + 1;
            for (let index = 0; index < count; index++) {
                // How far the tip is from the parent's end, and below nothing once it has run into it.
                const tip = beam.once ? start - (start + tail) * moved : (index - moved) * LIGHT_GAP * scale;
                const from = Math.max(tip, until);
                // Longer than the tail: round a corner, the gradient reaches further along the path.
                const to = Math.min(tip + tail * 1.42, start);
                if (from >= to) continue;
                const at = beam.measure.getPointAtLength(Math.max(0, tip));
                const past = Math.min(0, tip);
                const cx = at.x + (next.x - end.x) * past;
                const cy = at.y + (next.y - end.y) * past;
                if (
                    cx + tail < view.left ||
                    cx - tail > view.right ||
                    cy + tail < view.top ||
                    cy - tail > view.bottom
                ) {
                    continue;
                }
                const pieces = beam.dashed ? dashesWithin(from, to, start, unit) : [[from, to]];
                if (!pieces.length) continue;
                const gradient = context.createRadialGradient(cx, cy, 0, cx, cy, tail);
                gradient.addColorStop(0.06, color(colors.light, 1));
                gradient.addColorStop(0.3, color(colors.beam, 1));
                gradient.addColorStop(0.6, color(colors.beam, 0.6));
                gradient.addColorStop(1, color(colors.beam, 0));
                context.strokeStyle = gradient;
                context.setLineDash(pieces.flatMap(([a, b], piece) => [b - a, (pieces[piece + 1]?.[0] ?? 99999) - b]));
                context.lineDashOffset = -pieces[0][0];
                context.stroke(beam.path);
            }
        }

        // The rings stay on top: the light is cut away where they are, showing the drawing underneath.
        context.globalAlpha = 1;
        context.globalCompositeOperation = 'destination-out';
        context.beginPath();
        for (const beam of beams) {
            for (const ring of beam.rings) {
                context.moveTo(ring.x + RING, ring.y);
                context.arc(ring.x, ring.y, RING, 0, Math.PI * 2);
            }
        }
        context.fill();
        context.globalCompositeOperation = 'source-over';
        if (running) frame = requestAnimationFrame(draw);
    };

    const wake = () => {
        if (!frame) frame = requestAnimationFrame(draw);
    };

    return {
        attach: (element: HTMLCanvasElement | null) => {
            resize?.disconnect();
            theme?.disconnect();
            canvas = element;
            if (!element) {
                cancelAnimationFrame(frame);
                frame = 0;
                return;
            }
            resize = new ResizeObserver(([{ contentRect }]) => {
                const ratio = window.devicePixelRatio || 1;
                width = contentRect.width;
                height = contentRect.height;
                element.width = Math.round(width * ratio);
                element.height = Math.round(height * ratio);
                wake();
            });
            resize.observe(element);
            theme = new MutationObserver(() => (colors = null));
            theme.observe(document.documentElement, { attributes: true });
        },
        add: (light: Light): Lit | null => {
            if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) return null;
            const measure = document.createElementNS('http://www.w3.org/2000/svg', 'path');
            measure.setAttribute('d', light.d);
            const beam: Beam = {
                ...light,
                path: new Path2D(light.d),
                measure,
                start: measure.getTotalLength(),
                end: measure.getPointAtLength(0),
                next: measure.getPointAtLength(1),
                began: performance.now(),
                left: 0,
            };
            beams.add(beam);
            wake();
            return {
                set: (next) => {
                    Object.assign(beam, next);
                    wake();
                },
                // A faded beam stays listed, unpainted, until its line lets it go.
                fade: (out) => {
                    beam.left = out ? performance.now() : 0;
                    wake();
                },
                remove: () => {
                    beams.delete(beam);
                    wake();
                },
            };
        },
    };
}

export type LightLayer = ReturnType<typeof createLightLayer>;
