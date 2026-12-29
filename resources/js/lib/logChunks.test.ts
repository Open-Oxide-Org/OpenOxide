import { describe, expect, it } from 'vite-plus/test';
import { chunkUrl, mergeTail, prependedCount } from './logChunks';

describe('prependedCount', () => {
    it('counts lines added above, even as the tail grows', () => {
        expect(prependedCount(['c', 'd'], ['a', 'b', 'c', 'd', 'e'])).toBe(2);
    });

    it('is zero when lines were only appended or replaced', () => {
        expect(prependedCount(['a', 'b'], ['a', 'b', 'c'])).toBe(0);
        expect(prependedCount(['a', 'b'], ['x', 'y'])).toBe(0);
        expect(prependedCount([], ['a'])).toBe(0);
    });

    it('ignores the last line still being written', () => {
        expect(prependedCount(['b', 'c', 'par'], ['a', 'b', 'c', 'partial'])).toBe(1);
    });
});

describe('mergeTail', () => {
    it('keeps the lines before a later tail, counting bytes', () => {
        expect(mergeTail({ text: 'é\nb\n', start: 10 }, { text: 'b\nc\n', start: 13 })).toEqual({
            text: 'é\nb\nc\n',
            start: 10,
        });
    });

    it('takes the server copy when it reaches back far enough or leaves a gap', () => {
        expect(mergeTail({ text: 'b\n', start: 2 }, { text: 'a\nb\n', start: 0 }).start).toBe(0);
        expect(mergeTail({ text: 'a\n', start: 0 }, { text: 'z\n', start: 90 })).toEqual({ text: 'z\n', start: 90 });
    });
});

describe('chunkUrl', () => {
    it('adds to an existing query', () => {
        expect(chunkUrl('/a/log', {})).toBe('/a/log');
        expect(chunkUrl('/a/log', { before: 4 })).toBe('/a/log?before=4');
        expect(chunkUrl('/a/log?setup=1', { before: 4 })).toBe('/a/log?setup=1&before=4');
    });
});
