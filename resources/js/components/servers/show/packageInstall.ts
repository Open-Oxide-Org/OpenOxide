import { useEffect, useRef, useState } from 'react';
import { stripAnsi } from '../../../lib/logFormat';
import { toast } from '../../../lib/toast';
import { isActive, type PackageRun, type usePackageRuns } from './PackageRunSheet';

export interface InstallFailure {
    run: PackageRun;
    reason: string;
    /** The end of the output, where package managers say what went wrong. */
    tail: string[];
}

export type InstallState =
    | { kind: 'idle' }
    | { kind: 'installing'; line: string | undefined }
    | { kind: 'installed' }
    | { kind: 'failed'; failure: InstallFailure };

const TAIL_LINES = 8;
/** Enough of the log's end to hold the tail, so a long log is not split again on every chunk. */
const TAIL_CHARS = 8_000;
const ERROR_LINE = /^(E: |dpkg: error|error: |No match for argument|No package .* available|Package '.*' not found)/i;

export const isErrorLine = (line: string) => ERROR_LINE.test(line);

/** The last lines a terminal would show; a carriage return rewrites its line. */
export function logTail(log: string, count = TAIL_LINES): string[] {
    return stripAnsi(log.slice(-TAIL_CHARS))
        .split(/\r?\n/)
        .map((line) => line.slice(line.lastIndexOf('\r') + 1).trimEnd())
        .filter(Boolean)
        .slice(-count);
}

/** What the package manager said, or else what the panel did. */
export function failureReason(log: string, message: string | null): string {
    const said = logTail(log, Infinity).find(isErrorLine);
    return said?.replace(/^(E|error): /i, '') ?? message ?? 'The package manager gave no reason.';
}

const without = (failures: ReadonlyMap<string, InstallFailure>, name: string) => {
    const next = new Map(failures);
    next.delete(name);
    return next;
};

/** Installs started from the cards, followed there; the full log opens only when nobody is watching a failure. */
export function useCardInstalls(runs: ReturnType<typeof usePackageRuns>, open: boolean) {
    const { run, log } = runs;
    const [requested, setRequested] = useState<string | null>(null);
    const [done, setDone] = useState<ReadonlySet<string>>(new Set());
    const [failures, setFailures] = useState<ReadonlyMap<string, InstallFailure>>(new Map());
    const watched = useRef<number | null>(null);
    const startedHere = useRef(false);

    useEffect(() => {
        if (!open) return;
        setRequested(null);
        setDone(new Set());
        setFailures(new Map());
    }, [open]);

    useEffect(() => {
        if (run?.operation !== 'install') return;
        if (isActive(run)) {
            watched.current = run.id;
            return;
        }
        // An older run, only being looked at.
        if (watched.current !== run.id) return;
        watched.current = null;
        const mine = startedHere.current;
        startedHere.current = false;

        const [name] = run.packages;
        if (run.status === 'succeeded') {
            setDone((current) => new Set(current).add(name));
            if (!open) toast.success(`${name} installed`);
            return;
        }
        const failure = { run, reason: failureReason(log, run.message), tail: logTail(log) };
        setFailures((current) => new Map(current).set(name, failure));
        if (!open && mine) runs.setOpen(true);
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [run]);

    const running = run?.operation === 'install' && isActive(run) ? run.packages[0] : null;
    const active = runs.starting ? requested : running;
    const busy = runs.starting || isActive(run);

    const install = (name: string, onInvalid: (message: string) => void) => {
        if (busy) return;
        setRequested(name);
        setFailures((current) => without(current, name));
        runs.start('install', [name], {
            quiet: true,
            onStarted: () => {
                startedHere.current = true;
            },
            onInvalid,
        });
    };

    const stateOf = (name: string, installed: boolean): InstallState => {
        if (name === active) return { kind: 'installing', line: runs.starting ? undefined : logTail(log, 1)[0] };
        const failure = failures.get(name);
        if (failure) return { kind: 'failed', failure };
        return { kind: installed || done.has(name) ? 'installed' : 'idle' };
    };

    return {
        active,
        busy,
        done,
        /** Names whose progress must stay in view even when the list below does not hold them. */
        pinned: [...new Set([active, requested && done.has(requested) ? requested : null, ...failures.keys()])].flatMap(
            (name) => name ?? [],
        ),
        install,
        stateOf,
        dismiss: (name: string) => setFailures((current) => without(current, name)),
        /** Lets go of a finished install once the list moves on. */
        settle: () => {
            if (!busy) setRequested(null);
        },
    };
}
