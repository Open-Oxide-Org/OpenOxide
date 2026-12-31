/** Following a log by being told when it grows, instead of asking on a timer. */

/** Runs `run` one at a time; calls that arrive while it runs make it run once more. */
export function coalesced(run: () => Promise<unknown>): () => void {
    let busy = false;
    let again = false;
    const start = () => {
        if (busy) {
            again = true;
            return;
        }
        busy = true;
        void run().finally(() => {
            busy = false;
            if (!again) return;
            again = false;
            start();
        });
    };
    return start;
}

interface Stream {
    addEventListener: (name: string, listener: () => void) => void;
    close: () => void;
}

interface Page {
    visibilityState: DocumentVisibilityState;
    addEventListener: (name: 'visibilitychange', listener: () => void) => void;
    removeEventListener: (name: 'visibilitychange', listener: () => void) => void;
}

/**
 * Calls `onGrow` for each `grown` event of the stream at `url`, and once more when it closes: for
 * good (`done`), or until the page is shown again (`ended`). No stream is held while the page is
 * hidden. A dropped connection is reopened by the browser. Returns the way to stop.
 */
export function followLogStream(
    url: string,
    onGrow: () => void,
    open: (url: string) => Stream = (address) => new EventSource(address),
    page: Page = document,
    onEnded?: () => void,
): () => void {
    let stream: Stream | undefined;
    let over = false;
    const close = () => {
        stream?.close();
        stream = undefined;
    };
    const last = () => {
        close();
        onGrow();
    };
    const ended = () => {
        last();
        onEnded?.();
    };
    const done = () => {
        over = true;
        last();
    };
    const connect = () => {
        close();
        if (over || page.visibilityState !== 'visible') return;
        stream = open(url);
        stream.addEventListener('grown', onGrow);
        stream.addEventListener('done', done);
        stream.addEventListener('ended', ended);
    };
    page.addEventListener('visibilitychange', connect);
    connect();
    return () => {
        page.removeEventListener('visibilitychange', connect);
        close();
    };
}
