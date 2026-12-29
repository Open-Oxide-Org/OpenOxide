/** Glyphs rasterised on demand into one texture, so any script in a table name can be drawn. */
import { type Face, paintGlyph } from './scene';
import type { Theme } from './theme';

const COLUMNS = 32;

export interface Atlas {
    /** Cell size in texels, and the room left of the pen. */
    cellW: number;
    cellH: number;
    pad: number;
    /** The font size the cells hold, in texels. */
    size: number;
    canvas: HTMLCanvasElement;
    /** True until the texture has been uploaded again. */
    stale: boolean;
    glyph(character: string, face: Face): number;
}

export function createAtlas(size: number, theme: Theme): Atlas {
    const pad = Math.ceil(size * 0.15) + 1;
    // Wide enough for the widest letter of the title face.
    const cellW = Math.ceil(size * 1.1) + pad * 2;
    const cellH = Math.ceil(size * 1.5);
    const canvas = document.createElement('canvas');
    canvas.width = cellW * COLUMNS;
    canvas.height = cellH * 4;
    const context = canvas.getContext('2d', { willReadFrequently: true })!;
    const slots = new Map<string, number>();
    const atlas: Atlas = {
        cellW,
        cellH,
        pad,
        size,
        canvas,
        stale: true,
        glyph(character, face) {
            const key = face + character;
            const found = slots.get(key);
            if (found !== undefined) return found;
            const slot = slots.size;
            const row = Math.floor(slot / COLUMNS);
            if ((row + 1) * cellH > canvas.height) {
                // A resize clears the canvas, so what is drawn is carried across.
                const height = canvas.height * 2;
                if (height > 4096) return 0;
                const kept = context.getImageData(0, 0, canvas.width, canvas.height);
                canvas.height = height;
                context.putImageData(kept, 0, 0);
            }
            context.fillStyle = '#fff';
            const x = (slot % COLUMNS) * cellW + pad;
            // A whole texel down, so a glyph copied one to one stays sharp.
            paintGlyph(context, character, x, row * cellH + Math.floor(cellH / 2), size, face, theme);
            slots.set(key, slot);
            atlas.stale = true;
            return slot;
        },
    };
    atlas.glyph(' ', 0);
    return atlas;
}

export const ATLAS_COLUMNS = COLUMNS;
