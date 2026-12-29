/** A uniform grid over the diagram, stored as compressed rows: `start[cell]..start[cell + 1]` indexes `items`. */
export interface Grid {
    size: number;
    x: number;
    y: number;
    across: number;
    down: number;
    start: Uint32Array;
    items: Uint32Array;
}

export interface Boxes {
    n: number;
    X: Float32Array;
    Y: Float32Array;
    W: Float32Array;
    H: Float32Array;
}

const clamp = (value: number, last: number) => Math.max(0, Math.min(last, value));
const column = (grid: Grid, x: number) => clamp(Math.floor((x - grid.x) / grid.size), grid.across - 1);
const row = (grid: Grid, y: number) => clamp(Math.floor((y - grid.y) / grid.size), grid.down - 1);

export function extent({ n, X, Y, W, H }: Boxes) {
    let [left, top, right, bottom] = [Infinity, Infinity, -Infinity, -Infinity];
    for (let i = 0; i < n; i++) {
        left = Math.min(left, X[i]);
        top = Math.min(top, Y[i]);
        right = Math.max(right, X[i] + W[i]);
        bottom = Math.max(bottom, Y[i] + H[i]);
    }
    return n ? { x: left, y: top, width: right - left, height: bottom - top } : { x: 0, y: 0, width: 0, height: 0 };
}

/**
 * With `cover`, a box is listed in every cell it touches (for hit tests); without, only in the cell of its
 * corner (for drawing each box once).
 */
export function buildGrid(boxes: Boxes, size: number, cover: boolean): Grid {
    const { x, y, width, height } = extent(boxes);
    const grid: Grid = {
        size,
        x,
        y,
        across: Math.floor(width / size) + 1,
        down: Math.floor(height / size) + 1,
        start: new Uint32Array(0),
        items: new Uint32Array(0),
    };
    const start = new Uint32Array(grid.across * grid.down + 1);
    const each = (visit: (cell: number, item: number) => void) => {
        for (let i = 0; i < boxes.n; i++) {
            const x0 = column(grid, boxes.X[i]);
            const y0 = row(grid, boxes.Y[i]);
            const x1 = cover ? column(grid, boxes.X[i] + boxes.W[i]) : x0;
            const y1 = cover ? row(grid, boxes.Y[i] + boxes.H[i]) : y0;
            for (let cy = y0; cy <= y1; cy++) for (let cx = x0; cx <= x1; cx++) visit(cy * grid.across + cx, i);
        }
    };
    each((cell) => start[cell]++);
    let sum = 0;
    for (let cell = 0; cell < start.length; cell++) start[cell] = sum += start[cell];
    const items = new Uint32Array(sum);
    // Filled from the back, so each cell ends with its items in order and `start` at its first.
    const placed: [number, number][] = [];
    each((cell, item) => placed.push([cell, item]));
    for (let k = placed.length - 1; k >= 0; k--) items[--start[placed[k][0]]] = placed[k][1];
    return { ...grid, start, items };
}

/** The inclusive range of cells a rectangle touches. */
export const cells = (grid: Grid, left: number, top: number, right: number, bottom: number) => ({
    x0: column(grid, left),
    y0: row(grid, top),
    x1: column(grid, right),
    y1: row(grid, bottom),
});

/**
 * The topmost box under a point. Moved boxes keep their old cells, so they are checked first from `moved`
 * (drawn last, so the latest is on top).
 */
export function hitBox(grid: Grid, boxes: Boxes, x: number, y: number, moved?: ReadonlySet<number>) {
    const inside = (i: number) =>
        x >= boxes.X[i] && y >= boxes.Y[i] && x <= boxes.X[i] + boxes.W[i] && y <= boxes.Y[i] + boxes.H[i];
    if (moved?.size) {
        let found = -1;
        for (const i of moved) if (inside(i)) found = i;
        if (found >= 0) return found;
    }
    const cx = Math.floor((x - grid.x) / grid.size);
    const cy = Math.floor((y - grid.y) / grid.size);
    if (cx < 0 || cy < 0 || cx >= grid.across || cy >= grid.down) return -1;
    const cell = cy * grid.across + cx;
    for (let k = grid.start[cell + 1] - 1; k >= grid.start[cell]; k--) {
        const i = grid.items[k];
        if (!moved?.has(i) && inside(i)) return i;
    }
    return -1;
}
