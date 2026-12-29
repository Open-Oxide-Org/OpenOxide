import { MARK } from './diagramLayout';

/** Where the pieces of a line between two distances along it are drawn, given that it is dashed like `.erd-dashed`. */
export function dashesWithin(from: number, to: number, length: number, unit: number) {
    // Solid at both ends, where the marks are.
    const pieces = [[0, MARK]];
    const first = Math.max(0, Math.floor((from - MARK) / (8 * unit)));
    for (let at = MARK + first * 8 * unit; at < Math.min(to, length - MARK); at += 8 * unit) {
        pieces.push([at, Math.min(at + 3 * unit, length - MARK)]);
    }
    pieces.push([length - MARK, length]);
    return pieces.map(([a, b]) => [Math.max(a, from), Math.min(b, to)]).filter(([a, b]) => b > a);
}
