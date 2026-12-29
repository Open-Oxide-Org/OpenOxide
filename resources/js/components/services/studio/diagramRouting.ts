/**
 * Orthogonal routing for relation lines: every line leaves its own port beside a column row, travels in the
 * lanes between cards, never under one, and avoids running along a lane another line already took. Lines of
 * one bundle are the exception: they are drawn to share a trunk.
 */
export interface Box {
    x: number;
    y: number;
    width: number;
    height: number;
}

export type Side = 'left' | 'right';

export interface Point {
    x: number;
    y: number;
}

export interface Port extends Point {
    side: Side;
}

/** How far a line runs straight out of a card, which is also the room its crow's foot mark needs. */
export const STUB = 30;
export const RADIUS = 12;
/** Half the break in a wire where an unrelated one passes over it. */
export const GAP = 4;
const CLEAR = 12;
const LANE = 8;
/** Lanes closer than this read as one line. */
const APART = 7;
const BEND = 60;
const CROSS = 40;
/** What a length of a bundle's own trunk costs, against the same length of free lane. */
const SHARE = 0.5;
/** Past this many cards, extra lanes cost more than they help. */
const DENSE = 90;

const out = (side: Side) => (side === 'left' ? -1 : 1);

/** Sorted coordinates, keeping every required one and only those optional ones that are not crowding another. */
function lanes(required: number[], optional: number[]) {
    const kept = [...new Set(required.map(Math.round))].sort((a, b) => a - b);
    const near = (value: number) => {
        let low = 0;
        let high = kept.length;
        while (low < high) {
            const middle = (low + high) >> 1;
            if (kept[middle] < value) low = middle + 1;
            else high = middle;
        }
        return { at: low, crowded: kept[low] - value < LANE || value - kept[low - 1] < LANE };
    };
    for (const value of optional.map(Math.round)) {
        const { at, crowded } = near(value);
        if (!crowded) kept.splice(at, 0, value);
    }
    return kept;
}

/** A binary heap of states keyed by estimated total cost. */
function queue() {
    const keys: number[] = [];
    const values: number[] = [];
    const swap = (a: number, b: number) => {
        [keys[a], keys[b]] = [keys[b], keys[a]];
        [values[a], values[b]] = [values[b], values[a]];
    };
    return {
        push(key: number, value: number) {
            keys.push(key);
            values.push(value);
            for (let at = keys.length - 1; at > 0;) {
                const up = (at - 1) >> 1;
                if (keys[up] <= keys[at]) break;
                swap(up, at);
                at = up;
            }
        },
        pop(): number | undefined {
            if (!keys.length) return undefined;
            swap(0, keys.length - 1);
            keys.pop();
            const top = values.pop();
            for (let at = 0; ;) {
                let next = at * 2 + 1;
                if (next >= keys.length) break;
                if (next + 1 < keys.length && keys[next + 1] < keys[next]) next++;
                if (keys[at] <= keys[next]) break;
                swap(at, next);
                at = next;
            }
            return top;
        },
    };
}

/** Drops points that lie on a straight run. */
function simplify(points: Point[]) {
    return points.filter((point, index) => {
        const before = points[index - 1];
        const after = points[index + 1];
        if (!before || !after) return true;
        return !((before.x === point.x && point.x === after.x) || (before.y === point.y && point.y === after.y));
    });
}

export interface Line {
    from: Port;
    to: Port;
    /** Lines naming the same bundle may share a trunk. */
    bundle: string;
}

export function routeLines(boxes: Box[], lines: Line[]): Point[][] {
    if (!lines.length) return [];
    const ends = lines.flatMap(({ from, to }) => [from, to]);
    const offsets = boxes.length > DENSE ? [1] : [1, 2, 3, 4, 5];
    const beside = (at: number, direction: number) => offsets.map((n) => at + direction * (CLEAR + 2 + n * LANE));
    const xs = lanes(
        ends.map((end) => end.x + out(end.side) * STUB),
        boxes.flatMap((box) => [...beside(box.x, -1), ...beside(box.x + box.width, 1)]),
    );
    const ys = lanes(
        ends.map((end) => end.y),
        boxes.flatMap((box) => [...beside(box.y, -1), ...beside(box.y + box.height, 1)]),
    );
    const width = xs.length;
    const count = width * ys.length;

    // Segment `i` runs from vertex `i` to its right (across) or downward (down) neighbour.
    const blockedAcross = new Uint8Array(count);
    const blockedDown = new Uint8Array(count);
    const first = (values: number[], value: number) => {
        let low = 0;
        let high = values.length;
        while (low < high) {
            const middle = (low + high) >> 1;
            if (values[middle] <= value) low = middle + 1;
            else high = middle;
        }
        return low;
    };
    for (const box of boxes) {
        const [left, right] = [box.x - CLEAR, box.x + box.width + CLEAR];
        const [top, bottom] = [box.y - CLEAR, box.y + box.height + CLEAR];
        for (let row = first(ys, top); row < ys.length && ys[row] < bottom; row++) {
            for (let column = Math.max(0, first(xs, left) - 1); column < width && xs[column] < right; column++) {
                blockedAcross[row * width + column] = 1;
            }
        }
        for (let column = first(xs, left); column < width && xs[column] < right; column++) {
            for (let row = Math.max(0, first(ys, top) - 1); row < ys.length && ys[row] < bottom; row++) {
                blockedDown[row * width + column] = 1;
            }
        }
    }

    const usedAcross = new Uint8Array(count);
    const usedDown = new Uint8Array(count);
    // Which bundle holds a segment: its number, or -1 once a second one has joined.
    const ownAcross = new Int32Array(count);
    const ownDown = new Int32Array(count);
    const bundles = new Map<string, number>();
    for (const { bundle } of lines) if (!bundles.has(bundle)) bundles.set(bundle, bundles.size + 1);
    const take = (used: Uint8Array, own: Int32Array, segment: number, bundle: number) => {
        if (own[segment] === bundle) return;
        own[segment] = own[segment] ? -1 : bundle;
        used[segment] = Math.min(3, used[segment] + 1);
    };
    const cost = new Float64Array(count * 2);
    const previous = new Int32Array(count * 2);
    const seen = new Int32Array(count * 2);
    const done = new Int32Array(count * 2);
    const column = new Map(xs.map((x, index) => [x, index]));
    const row = new Map(ys.map((y, index) => [y, index]));
    const vertex = (port: Port) =>
        row.get(Math.round(port.y))! * width + column.get(Math.round(port.x + out(port.side) * STUB))!;

    const route = (line: number): Point[] => {
        const { from, to } = lines[line];
        const bundle = bundles.get(lines[line].bundle)!;
        const stamp = line + 1;
        const start = vertex(from);
        const goal = vertex(to);
        const goalX = xs[goal % width];
        const goalY = ys[(goal / width) | 0];
        const open = queue();
        // A state is a vertex and whether it was reached vertically.
        cost[start * 2] = 0;
        previous[start * 2] = -1;
        seen[start * 2] = stamp;
        open.push(0, start * 2);
        let found = -1;
        for (let state = open.pop(); state !== undefined; state = open.pop()) {
            if (done[state] === stamp) continue;
            done[state] = stamp;
            const at = state >> 1;
            const vertical = state & 1;
            if (at === goal) {
                found = state;
                break;
            }
            const x = at % width;
            const y = (at / width) | 0;
            // Right, left, down, up; no arrays, this is the hot loop.
            for (let way = 0; way < 4; way++) {
                const turned = way >> 1;
                const direction = way & 1 ? -1 : 1;
                if (turned ? (direction < 0 ? y === 0 : y + 1 >= ys.length) : direction < 0 ? x === 0 : x + 1 >= width)
                    continue;
                const next = at + direction * (turned ? width : 1);
                const segment = direction < 0 ? next : at;
                if (turned ? blockedDown[segment] : blockedAcross[segment]) continue;
                // Never double back into the stub a line leaves from or arrives by.
                if (at === start && !turned && direction !== out(from.side)) continue;
                if (next === goal && !turned && direction === out(to.side)) continue;
                const nx = next % width;
                const ny = (next / width) | 0;
                const length = turned ? Math.abs(ys[ny] - ys[y]) : Math.abs(xs[nx] - xs[x]);
                const mine = (turned ? ownDown : ownAcross)[segment] === bundle;
                const taken = mine ? 0 : turned ? usedDown[segment] : usedAcross[segment];
                const crossing = turned
                    ? usedAcross[next] && usedAcross[next - 1] && ownAcross[next] !== bundle
                    : usedDown[next] && usedDown[next - width] && ownDown[next] !== bundle;
                let total =
                    cost[state] + length * (mine ? SHARE : 1) + taken * (length * 8 + 30) + (crossing ? CROSS : 0);
                if (turned !== vertical) total += BEND;
                if (next === goal && turned) total += BEND;
                const key = next * 2 + turned;
                if (done[key] === stamp || (seen[key] === stamp && cost[key] <= total)) continue;
                seen[key] = stamp;
                cost[key] = total;
                previous[key] = state;
                // Scaled like a shared trunk, so the estimate never overshoots the cheapest way.
                open.push(total + SHARE * (Math.abs(xs[nx] - goalX) + Math.abs(ys[ny] - goalY)), key);
            }
        }

        const points: Point[] = [];
        for (let state = found; state >= 0; state = previous[state]) {
            const at = state >> 1;
            points.push({ x: xs[at % width], y: ys[(at / width) | 0] });
            const before = previous[state];
            if (before < 0) continue;
            const other = before >> 1;
            const low = Math.min(at, other);
            const high = Math.max(at, other);
            // Mark the segment between these adjacent vertices, and its twins on lanes too close to tell apart.
            if (state & 1) {
                const x = low % width;
                for (let near = x - 2; near <= x + 2; near++) {
                    if (Math.abs(xs[near] - xs[x]) < APART) take(usedDown, ownDown, low + near - x, bundle);
                }
            } else if (high - low === 1) {
                const y = (low / width) | 0;
                for (let near = y - 2; near <= y + 2; near++) {
                    if (Math.abs(ys[near] - ys[y]) < APART)
                        take(usedAcross, ownAcross, low + (near - y) * width, bundle);
                }
            }
        }
        points.reverse();
        // Cards dragged onto each other can wall a port in; a plain elbow still shows the relation.
        if (found < 0) {
            const [a, b] = [from.x + out(from.side) * STUB, to.x + out(to.side) * STUB];
            const middle = (a + b) / 2;
            points.push({ x: a, y: from.y }, { x: middle, y: from.y }, { x: middle, y: to.y }, { x: b, y: to.y });
        }
        return simplify([{ x: from.x, y: from.y }, ...points, { x: to.x, y: to.y }]);
    };

    // Short lines first: they have the fewest ways round.
    const span = ({ from, to }: { from: Port; to: Port }) => Math.abs(from.x - to.x) + Math.abs(from.y - to.y);
    const order = lines.map((_, index) => index).sort((a, b) => span(lines[a]) - span(lines[b]));
    const routes: Point[][] = [];
    for (const index of order) routes[index] = route(index);
    return snap(
        routes,
        lines.map((line) => line.bundle),
    );
}

/** Puts a bundle's runs that are too close to tell apart onto one line, rather than two hairlines. */
function snap(routes: Point[][], bundles: string[]) {
    for (const axis of ['x', 'y'] as const) {
        const other = axis === 'x' ? 'y' : 'x';
        const held = new Map<string, number[]>();
        const movable: { bundle: string; a: Point; b: Point }[] = [];
        routes.forEach((points, index) => {
            const bundle = bundles[index];
            for (let at = 1; at < points.length; at++) {
                const [a, b] = [points[at - 1], points[at]];
                if (a[axis] !== b[axis] || a[other] === b[other]) continue;
                // The runs at either end belong to their ports, which stay put.
                if (at === 1 || at === points.length - 1) {
                    const values = held.get(bundle);
                    if (values) values.push(a[axis]);
                    else held.set(bundle, [a[axis]]);
                } else movable.push({ bundle, a, b });
            }
        });
        for (const { bundle, a, b } of movable) {
            const lines = held.get(bundle) ?? [];
            const near = lines.find((value) => Math.abs(value - a[axis]) < APART);
            if (near === undefined) held.set(bundle, [...lines, a[axis]]);
            else a[axis] = b[axis] = near;
        }
    }
    return routes.map(simplify);
}

/** Where each line's upright runs pass under a run of another bundle, and so are broken. */
export function crossings(routes: Point[][], bundles: string[]): Point[][] {
    const across = routes.flatMap((points, index) =>
        points.slice(1).flatMap((end, at) => {
            const start = points[at];
            if (start.y !== end.y) return [];
            const [low, high] = [Math.min(start.x, end.x), Math.max(start.x, end.x)];
            return [{ bundle: bundles[index], y: end.y, low, high }];
        }),
    );
    across.sort((a, b) => a.y - b.y);
    /** The first level run lower than `y`, so an upright run only looks at those beside it. */
    const below = (y: number) => {
        let low = 0;
        let high = across.length;
        while (low < high) {
            const middle = (low + high) >> 1;
            if (across[middle].y <= y) low = middle + 1;
            else high = middle;
        }
        return low;
    };
    // A break this near a corner would bite into its curve.
    const clear = RADIUS + GAP;
    return routes.map((points, index) => {
        const found: Point[] = [];
        for (let at = 1; at < points.length; at++) {
            const [start, end] = [points[at - 1], points[at]];
            if (start.x !== end.x) continue;
            const [top, bottom] = [Math.min(start.y, end.y) + clear, Math.max(start.y, end.y) - clear];
            const under = new Set<number>();
            for (let next = below(top); next < across.length && across[next].y < bottom; next++) {
                const run = across[next];
                if (run.bundle !== bundles[index] && run.low < end.x && run.high > end.x) under.add(run.y);
            }
            const ys = [...under].sort((a, b) => (end.y > start.y ? a - b : b - a));
            found.push(...ys.map((y) => ({ x: end.x, y })));
        }
        return found;
    });
}

/** The length of a line through the points, its corners taken square. */
export const lengthOf = (points: Point[]) =>
    points.slice(1).reduce((sum, { x, y }, at) => sum + Math.abs(x - points[at].x) + Math.abs(y - points[at].y), 0);

/** How far two lines from one point run together before they part. */
export function sharedLength(a: Point[], b: Point[]) {
    let shared = 0;
    for (let at = 1; at < a.length && at < b.length; at++) {
        const [from, one, two] = [a[at - 1], a[at], b[at]];
        const [ax, ay, bx, by] = [one.x - from.x, one.y - from.y, two.x - from.x, two.y - from.y];
        // Runs are upright or level, so they part here unless they point the same way.
        if (ax * bx + ay * by <= 0) break;
        shared += Math.min(Math.abs(ax + ay), Math.abs(bx + by));
        if (ax !== bx || ay !== by) break;
    }
    return shared;
}

/** An SVG path through the points with softened corners, broken at `cuts` on its upright runs. */
export function pathOf(points: Point[], cuts: Point[] = []) {
    return points
        .map((point, index) => {
            const before = points[index - 1];
            const after = points[index + 1];
            if (!before) return `M${point.x} ${point.y}`;
            let path = '';
            if (before.x === point.x) {
                const down = Math.sign(point.y - before.y);
                // In the order the run is travelled, which is how `crossings` lists them.
                for (const { x, y } of cuts) {
                    if (x !== point.x || (y - before.y) * down <= 0 || (point.y - y) * down <= 0) continue;
                    path += `L${x} ${y - GAP * down}M${x} ${y + GAP * down}`;
                }
            }
            if (!after) return `${path}L${point.x} ${point.y}`;
            // A run between two corners is shared by both; one at an end is this corner's alone.
            const room = (other: Point, last: boolean) =>
                Math.hypot(other.x - point.x, other.y - point.y) / (last ? 1 : 2);
            const radius = Math.min(RADIUS, room(before, index === 1), room(after, index === points.length - 2));
            const toward = (other: Point) => {
                const by = radius / (Math.hypot(other.x - point.x, other.y - point.y) || 1);
                return `${point.x + (other.x - point.x) * by} ${point.y + (other.y - point.y) * by}`;
            };
            return `${path}L${toward(before)}Q${point.x} ${point.y} ${toward(after)}`;
        })
        .join('');
}
