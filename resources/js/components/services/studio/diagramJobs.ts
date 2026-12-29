import { type Done, perform, type Work } from './diagramWork';
import workerUrl from './diagramWorker.ts?worker&url';

function startWorker() {
    const url = new URL(workerUrl, import.meta.url);
    if (url.origin === window.location.origin) return new Worker(url, { type: 'module' });
    // The dev server is another origin, which a worker cannot start from but can import from.
    const shim = URL.createObjectURL(new Blob([`import ${JSON.stringify(url.href)};`], { type: 'text/javascript' }));
    return new Worker(shim, { type: 'module' });
}

/**
 * One kind of work at a time, the latest wins: asking again abandons what is still being worked out. Where no
 * worker can run, the work is done here instead, later than the next paint.
 */
export function createJob(start: () => Worker = startWorker) {
    let worker: Worker | null = null;
    let busy = false;
    let broken = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const stop = () => {
        clearTimeout(timer);
        worker?.terminate();
        worker = null;
        busy = false;
    };
    return {
        run<W extends Work>(work: W, done: (result: Done<W>) => void) {
            if (busy) stop();
            busy = true;
            const inline = () => {
                timer = setTimeout(() => {
                    busy = false;
                    done(perform(work));
                });
            };
            if (broken) return inline();
            const fail = (error: unknown) => {
                console.warn('The diagram worker failed; laying out on the page instead.', error);
                broken = true;
                stop();
                busy = true;
                inline();
            };
            try {
                worker ??= start();
                worker.onmessage = ({ data }: MessageEvent<Done<W>>) => {
                    busy = false;
                    done(data);
                };
                worker.onerror = (event) => fail(event.message);
                worker.postMessage(work);
            } catch (error) {
                fail(error);
            }
        },
        stop,
    };
}
