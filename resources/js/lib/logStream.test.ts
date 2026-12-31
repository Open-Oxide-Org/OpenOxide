import { describe, expect, it, vi } from 'vite-plus/test';
import { coalesced, followLogStream } from './logStream';

function fakes() {
    const streams: { emit: (name: string) => void; closed: boolean }[] = [];
    const open = () => {
        const listeners: Record<string, () => void> = {};
        const stream = {
            closed: false,
            emit: (name: string) => listeners[name]?.(),
            addEventListener: (name: string, listener: () => void) => {
                listeners[name] = listener;
            },
            close: () => {
                stream.closed = true;
            },
        };
        streams.push(stream);
        return stream;
    };
    let changed: (() => void) | undefined;
    const page = {
        visibilityState: 'visible' as DocumentVisibilityState,
        addEventListener: (_: string, listener: () => void) => {
            changed = listener;
        },
        removeEventListener: () => {
            changed = undefined;
        },
    };
    const show = (state: DocumentVisibilityState) => {
        page.visibilityState = state;
        changed?.();
    };
    return { streams, open, page, show };
}

describe('followLogStream', () => {
    it('reads on each push and closes once nothing else is coming', () => {
        const { streams, open, page, show } = fakes();
        const grown = vi.fn();
        followLogStream('/log/stream', grown, open, page);

        streams[0].emit('grown');
        streams[0].emit('done');
        expect(grown).toHaveBeenCalledTimes(2);
        expect(streams[0].closed).toBe(true);

        show('visible');
        expect(streams).toHaveLength(1);
    });

    it('follows again when the page is shown after a follow ended', () => {
        const { streams, open, page, show } = fakes();
        const grown = vi.fn();
        const ended = vi.fn();
        followLogStream('/log/stream', grown, open, page, ended);

        streams[0].emit('ended');
        expect(grown).toHaveBeenCalledTimes(1);
        expect(ended).toHaveBeenCalledTimes(1);
        expect(streams[0].closed).toBe(true);

        show('visible');
        expect(streams).toHaveLength(2);
    });

    it('holds no stream while the page is hidden', () => {
        const { streams, open, page, show } = fakes();
        const stop = followLogStream('/log/stream', vi.fn(), open, page);

        show('hidden');
        expect(streams[0].closed).toBe(true);
        expect(streams).toHaveLength(1);

        show('visible');
        expect(streams).toHaveLength(2);
        stop();
        expect(streams[1].closed).toBe(true);
    });
});

describe('coalesced', () => {
    it('runs once more for any number of calls made while running', async () => {
        const finish: (() => void)[] = [];
        const run = vi.fn(() => new Promise<void>((resolve) => finish.push(resolve)));
        const start = coalesced(run);

        start();
        start();
        start();
        expect(run).toHaveBeenCalledTimes(1);

        finish[0]();
        await vi.waitFor(() => expect(run).toHaveBeenCalledTimes(2));
        finish[1]();
        await Promise.resolve();
        expect(run).toHaveBeenCalledTimes(2);
    });
});
