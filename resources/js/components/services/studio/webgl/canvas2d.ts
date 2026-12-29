/**
 * Canvas2D renderer for machines without hardware WebGL2. While the view moves it shifts the last picture
 * around, and paints it again once the movement is over or runs off its edge.
 */
import type { Camera } from './camera';
import { Tier, tierOf } from './lod';
import {
    ADVANCE,
    bodyText,
    createAdvance,
    type Emit,
    inkColors,
    paintGlyph,
    type Renderer,
    type Scene,
    titleText,
} from './scene';
import { cells } from './spatial';
import { CHUNK, SEGMENT } from './store';
import { blend, css } from './theme';
import { HEADER_HEIGHT } from '../diagramLayout';

/** How far past each edge the kept picture reaches, as a share of the view. */
const MARGIN = 0.25;

export function createCanvasRenderer(canvas: HTMLCanvasElement): Renderer {
    const screen = canvas.getContext('2d', { alpha: false });
    if (!screen) throw new Error('This browser cannot draw on a canvas');
    const tile = document.createElement('canvas');
    const paper = tile.getContext('2d', { alpha: false })!;
    let painted: (Camera & { dpr: number }) | null = null;

    function paint(state: Scene, camera: Camera, dpr: number, width: number, height: number) {
        const { store, theme } = state;
        const c = paper;
        const scale = camera.zoom * dpr;
        const tier = tierOf(camera.zoom);
        c.setTransform(1, 0, 0, 1, 0, 0);
        c.fillStyle = css(theme.canvas);
        c.fillRect(0, 0, width, height);
        c.setTransform(scale, 0, 0, scale, camera.x * dpr, camera.y * dpr);
        const left = -camera.x / camera.zoom;
        const top = -camera.y / camera.zoom;
        const right = left + width / scale;
        const bottom = top + height / scale;

        const lines = (relations: Iterable<number> | null, dashed: boolean, color: string, thick: number) => {
            c.strokeStyle = color;
            c.lineWidth = thick / scale;
            c.beginPath();
            const add = (k: number) => {
                if (!!store.dashes[k / SEGMENT] !== dashed) return;
                const [x1, y1, x2, y2] = store.segments.subarray(k, k + SEGMENT);
                if (Math.max(x1, x2) < left || Math.min(x1, x2) > right) return;
                if (Math.max(y1, y2) < top || Math.min(y1, y2) > bottom) return;
                if (Math.abs(x2 - x1) + Math.abs(y2 - y1) === 0) return;
                c.moveTo(x1, y1);
                c.lineTo(x2, y2);
            };
            if (relations === null) {
                for (let k = 0; k < store.segments.length; k += SEGMENT) add(k);
            } else {
                for (const e of relations) {
                    for (
                        let k = store.segmentStart[e] * SEGMENT;
                        k < store.segmentStart[e + 1] * SEGMENT;
                        k += SEGMENT
                    ) {
                        add(k);
                    }
                }
            }
            c.stroke();
        };
        const wire = state.dimWires ? theme.wireDim : theme.wire;
        for (const dashed of [false, true]) {
            // Dashing is costly without a GPU, so only the close view, with few lines in sight, has it.
            c.setLineDash(dashed && tier === Tier.Columns ? [(4 * dpr) / scale, (4 * dpr) / scale] : []);
            lines(null, dashed, css(wire, tier === Tier.Blocks ? 0.55 : 1), 1.75 * dpr);
            lines(state.wires, dashed, css(theme.focus), 2.5 * dpr);
        }
        c.setLineDash([]);

        const advance = createAdvance(theme);
        const inks = inkColors(theme).map((rgb) => css(rgb));
        // A whole string at a time: a character at a time is far slower without a GPU.
        const emit: Emit = (text, x, y, size, ink, face) => {
            c.fillStyle = inks[ink];
            paintGlyph(c, text, x, y, size, face, theme);
        };
        c.textBaseline = 'middle';
        const card = (i: number) => {
            c.globalAlpha = 1;
            const [x, y, w, h] = [store.X[i], store.Y[i], store.W[i], store.H[i]];
            if (x > right || y > bottom || x + w < left || y + h < top) return;
            const lit = state.focus.has(i) || state.near.has(i);
            const accent = theme.accents[store.group[i]];
            if (tier === Tier.Blocks) {
                c.fillStyle = css(blend(theme.canvas, accent, 0.6));
                c.fillRect(x, y, w, h);
                if (lit) {
                    c.strokeStyle = css(theme.focus);
                    c.lineWidth = 2 / camera.zoom;
                    c.strokeRect(x, y, w, h);
                }
                return;
            }
            const shape = () => {
                c.beginPath();
                c.roundRect(x, y, w, h, 8);
            };
            shape();
            c.fillStyle = css(tier === Tier.Cards ? blend(theme.card, accent, 0.16) : theme.card);
            c.fill();
            if (tier >= Tier.Names) {
                c.fillStyle = css(theme.header);
                c.beginPath();
                c.roundRect(x, y, w, HEADER_HEIGHT, [8, 8, 0, 0]);
                c.fill();
            }
            shape();
            c.strokeStyle = css(lit ? theme.focus : theme.border);
            c.lineWidth = (state.focus.has(i) ? 2 : 1) / camera.zoom;
            c.stroke();
            // What does not stand out keeps its card; only what is written on it fades.
            c.globalAlpha = state.dimTables && !lit ? 0.45 : 1;
            if (tier >= Tier.Names) titleText(store, i, camera.zoom, tier < Tier.Columns, emit, advance);
            if (tier === Tier.Columns) bodyText(store, i, emit, advance);
        };
        const grid = store.chunks;
        const { x0, y0, x1, y1 } = cells(grid, left - 360, top - CHUNK / 2, right, bottom);
        for (let y = y0; y <= y1; y++) {
            for (let k = grid.start[y * grid.across + x0]; k < grid.start[y * grid.across + x1 + 1]; k++) {
                if (!store.moved.has(grid.items[k])) card(grid.items[k]);
            }
        }
        store.moved.forEach(card);
        c.globalAlpha = 1;
        if (tier < Tier.Names) {
            c.textAlign = 'center';
            c.font = `600 ${13 / camera.zoom}px ${theme.mono}`;
            c.fillStyle = css(theme.text);
            for (const label of store.labels) {
                const half = (label.text.length * ADVANCE * 7) / camera.zoom;
                if (label.x + half < left || label.x - half > right) continue;
                c.fillText(label.text, label.x, label.y);
            }
            c.textAlign = 'left';
        }
    }

    return {
        kind: 'canvas2d',
        draw(state, camera, dpr, settled) {
            const [width, height] = [canvas.width, canvas.height];
            const tileWidth = Math.round(width * (1 + MARGIN * 2));
            const tileHeight = Math.round(height * (1 + MARGIN * 2));
            if (tile.width !== tileWidth || tile.height !== tileHeight) {
                tile.width = tileWidth;
                tile.height = tileHeight;
                painted = null;
            }
            // Where the kept picture lands under the camera as it is now.
            const place = (from: Camera) => {
                const k = camera.zoom / from.zoom;
                return { k, x: (camera.x - from.x * k) * dpr, y: (camera.y - from.y * k) * dpr };
            };
            let at = painted && painted.dpr === dpr ? place(painted) : null;
            const stale =
                !at ||
                at.k > 1.5 ||
                at.k < 0.67 ||
                at.x > 0 ||
                at.y > 0 ||
                at.x + tileWidth * at.k < width ||
                at.y + tileHeight * at.k < height ||
                (settled && (at.k !== 1 || tierOf(painted!.zoom) !== tierOf(camera.zoom)));
            if (stale) {
                painted = {
                    zoom: camera.zoom,
                    x: camera.x + (width * MARGIN) / dpr,
                    y: camera.y + (height * MARGIN) / dpr,
                    dpr,
                };
                paint(state, painted, dpr, tileWidth, tileHeight);
                at = place(painted);
            }
            screen.setTransform(1, 0, 0, 1, 0, 0);
            screen.drawImage(tile, at!.x, at!.y, tileWidth * at!.k, tileHeight * at!.k);
            return false;
        },
        moved() {
            painted = null;
        },
        emphasis() {
            painted = null;
        },
        dispose() {},
    };
}
