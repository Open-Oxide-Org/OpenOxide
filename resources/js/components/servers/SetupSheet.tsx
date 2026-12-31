import { router } from '@inertiajs/react';
import { RotateCcw, Wrench } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { useRetained } from '../../hooks/useRetained';
import { csrfToken } from '../../lib/csrfToken';
import { formatDuration, fullDate } from '../../lib/deployment-format';
import { errorMessage } from '../../lib/errorMessage';
import { isSettingUp, SETUP_STATUS, type SetupSummary } from '../../lib/serverSetup';
import { toast } from '../../lib/toast';
import { cn } from '../../lib/utils';
import { ConfirmDialog } from '../ListKit';
import { LogViewer } from '../services/LogViewer';
import { dotOption } from '../shared/OptionIcons';
import { Button } from '../ui/button';
import { DOT_CLASS } from '../ui/dot-label';
import { SearchSelect } from '../ui/search-select';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '../ui/sheet';
import { useOlderLog } from '../../hooks/useOlderLog';
import { useInvalidation } from '../../hooks/useLiveUpdates';

const MAX_RECONNECTS = 10;

interface SetupServer {
    id: number;
    name: string;
    host: string;
    port: number;
    username: string;
}

interface SetupRun extends SetupSummary {
    message: string | null;
}

/** `logs` only reads, `ask` confirms before the sheet opens, `run` was already confirmed. */
export interface SetupRequest {
    server: SetupServer;
    intent: 'logs' | 'ask' | 'run';
    key: number;
}

/** Cuts the job's completion sentence down to its facts; other wording passes through whole. */
function setupFacts(message: string) {
    const facts = message
        .replace(/^Server setup complete \((.*)\)\.$/, '$1')
        .replace(/Docker version ([^,]+)(, build [^,]+)?/, 'Docker $1')
        .replace(/agent ([^\s+]+)\+\S+/, 'agent $1')
        .replace(', see the log', ' (see the log)')
        .split(', ')
        .map((fact) => fact.charAt(0).toUpperCase() + fact.slice(1));
    return { text: facts.join(' · '), tone: facts.some((fact) => / not /.test(fact)) ? 'warning' : 'success' } as const;
}

const confirmCopy = (server: SetupServer) => ({
    title: `Set up ${server.name}?`,
    description: `Installs Docker, Traefik and the OpenOxide host agent on ${server.username}@${server.host} over SSH.`,
    confirmLabel: 'Run setup',
    tone: 'default' as const,
});

export function SetupSheet({ request, onClose }: { request: SetupRequest | null; onClose: () => void }) {
    const shown = useRetained(request);
    // A ref too: the dialog closes itself in the same tick it confirms.
    const confirmedRef = useRef<number | null>(null);
    const [confirmed, setConfirmed] = useState<number | null>(null);
    const unconfirmed = shown?.intent === 'ask' && shown.key !== confirmed;
    // Focus rests on the panel: the first field is the log search, which would raise a phone's keyboard.
    const panel = useRef<HTMLDivElement>(null);

    return (
        <>
            {shown && (
                <ConfirmDialog
                    open={!!request && unconfirmed}
                    onClose={() => {
                        if (confirmedRef.current !== shown.key) onClose();
                    }}
                    onConfirm={() => {
                        confirmedRef.current = shown.key;
                        setConfirmed(shown.key);
                    }}
                    {...confirmCopy(shown.server)}
                />
            )}
            <Sheet
                open={!!request && !unconfirmed}
                onOpenChange={(open) => {
                    if (!open) onClose();
                }}
            >
                <SheetContent
                    ref={panel}
                    initialFocus={panel}
                    side="right"
                    className="overflow-hidden p-0 outline-none focus-visible:outline-none sm:data-[side=right]:max-w-[920px]"
                >
                    {shown && !unconfirmed && (
                        <SetupRuns key={shown.key} server={shown.server} autoStart={shown.intent !== 'logs'} />
                    )}
                </SheetContent>
            </Sheet>
        </>
    );
}

const reloadServers = () => router.reload({ only: ['servers', 'server'] });

/** The closed picker shows only the label, so the start time is read from the open list. */
function runOption(run: SetupRun) {
    const { label, tone } = SETUP_STATUS[run.status];
    const took = run.finished_at ? ` · ${formatDuration(run.created_at, run.finished_at)}` : '';
    return {
        ...dotOption(String(run.id), `#${run.id} · ${label}${took}`, tone, isSettingUp(run)),
        detail: fullDate(run.created_at),
    };
}

function SetupRuns({ server, autoStart }: { server: SetupServer; autoStart: boolean }) {
    const [runs, setRuns] = useState<SetupRun[] | null>(null);
    const [selected, setSelected] = useState<number | null>(null);
    const [logs, setLogs] = useState('');
    const [logStart, setLogStart] = useState(0);
    const { head, older } = useOlderLog(
        selected === null ? null : `/servers/${server.id}/setup/log?setup=${selected}`,
        logStart,
    );
    const [problem, setProblem] = useState<string | null>(null);
    const [confirming, setConfirming] = useState(false);
    const [starting, setStarting] = useState(autoStart);
    const opened = useRef(false);

    const run = runs?.find((r) => r.id === selected);
    const busy = runs?.some(isSettingUp) ?? false;
    const running = !!run && isSettingUp(run);

    const loadRuns = useCallback(async () => {
        try {
            const res = await fetch(`/servers/${server.id}/setups`, { headers: { Accept: 'application/json' } });
            if (!res.ok) throw new Error(errorMessage(await res.text()) ?? undefined);
            const list = (await res.json()) as SetupRun[];
            setRuns(list);
            setSelected((current) => current ?? list[0]?.id ?? null);
        } catch {
            setProblem('Setup history could not be loaded.');
        }
    }, [server.id]);

    const start = useCallback(async () => {
        setStarting(true);
        setProblem(null);
        try {
            const res = await fetch(`/servers/${server.id}/setup`, {
                method: 'POST',
                headers: { Accept: 'application/json', 'X-XSRF-TOKEN': csrfToken() },
            });
            if (!res.ok) throw new Error(errorMessage(await res.text()) ?? undefined);
            const { id } = (await res.json()) as { id: number };
            setSelected(id);
            reloadServers();
        } catch (error) {
            const message = (error instanceof Error && error.message) || 'Server setup could not be started.';
            setProblem(message);
            toast.error(message);
        }
        await loadRuns();
        setStarting(false);
    }, [server.id, loadRuns]);

    useEffect(() => {
        if (opened.current) return;
        opened.current = true;
        void (autoStart ? start() : loadRuns());
    }, [autoStart, start, loadRuns]);

    useInvalidation('servers', (event) => {
        if (event.id === server.id) void loadRuns();
    });

    // The selected run's stream announces its own changes; a run in progress behind it needs one too.
    const behind = runs?.find((r) => isSettingUp(r) && r.id !== selected)?.id;
    useEffect(() => {
        if (behind === undefined) return;
        const source = new EventSource(`/servers/${server.id}/setup/stream?setup=${behind}`);
        source.addEventListener('status', () => void loadRuns());
        source.addEventListener('done', () => {
            source.close();
            void loadRuns();
            reloadServers();
        });
        return () => source.close();
    }, [server.id, behind, loadRuns]);

    useEffect(() => {
        setLogs('');
        setLogStart(0);
        if (selected === null) return;

        let source: EventSource;
        let retry: number | undefined;
        let attempts = 0;

        const follow = () => {
            source = new EventSource(`/servers/${server.id}/setup/stream?setup=${selected}`);
            // A new stream replays the run from its start.
            source.onopen = () => {
                setLogs('');
                setLogStart(0);
                setProblem(null);
            };
            source.addEventListener('status', () => void loadRuns());
            source.addEventListener('log', (event) => {
                attempts = 0;
                const { text, start } = JSON.parse((event as MessageEvent).data) as { text?: string; start?: number };
                if (start !== undefined) setLogStart(start);
                if (text) setLogs((prev) => prev + text);
            });
            source.addEventListener('done', () => {
                source.close();
                void loadRuns();
                reloadServers();
            });
            // Losing the stream says nothing about the queued job, so reconnect instead of failing it.
            const reconnect = () => {
                source.close();
                attempts += 1;
                if (attempts > MAX_RECONNECTS) {
                    setProblem('Connection lost. Setup may still be running; open the logs again to reconnect.');
                    return;
                }
                setProblem('Connection lost. Reconnecting…');
                retry = window.setTimeout(follow, 2000);
            };
            source.addEventListener('update', (event) => {
                if ((event as MessageEvent).data === '</stream>') reconnect();
            });
            source.onerror = reconnect;
        };
        follow();

        return () => {
            window.clearTimeout(retry);
            source.close();
        };
    }, [server.id, selected, loadRuns]);

    const failure = problem ?? (run?.status === 'failed' ? run.message : null);
    const summary = run?.status === 'succeeded' && run.message ? setupFacts(run.message) : null;
    const askRun = () => setConfirming(true);

    return (
        <>
            <SheetHeader className="gap-1.5 px-5 py-4 pr-14">
                <SheetTitle>Setup — {server.name}</SheetTitle>
                <SheetDescription className="font-mono">
                    {server.username}@{server.host}:{server.port}
                </SheetDescription>
                {summary && (
                    <p className="flex items-start gap-1.5 text-xs text-muted-foreground">
                        <span
                            aria-hidden
                            className={cn('mt-[5px] size-1.5 shrink-0 rounded-full', DOT_CLASS[summary.tone])}
                        />
                        {summary.text}
                    </p>
                )}
            </SheetHeader>

            {failure && (
                <div className="max-h-32 shrink-0 overflow-y-auto border-b border-danger-border bg-danger-bg px-5 py-2 text-xs break-words text-danger">
                    {failure}
                </div>
            )}

            {runs?.length === 0 && !starting ? (
                <div className="flex flex-1 flex-col items-center justify-center gap-4 p-8 text-center text-sm text-muted-foreground">
                    <p>Setup has not run on this server yet.</p>
                    <Button type="button" className="h-10 px-5" onClick={askRun}>
                        <Wrench className="size-3.5" /> Run setup
                    </Button>
                </div>
            ) : (
                <LogViewer
                    logs={head + logs}
                    older={older}
                    live={running}
                    className="flex-1"
                    leading={
                        run && (
                            <SearchSelect
                                aria-label="Setup run"
                                variant="toolbar"
                                active
                                className="min-w-60 rounded-md tabular-nums [&>svg:last-child]:ml-auto"
                                searchPlaceholder="Search runs…"
                                value={String(run.id)}
                                onValueChange={(value) => setSelected(Number(value))}
                                options={(runs ?? []).map(runOption)}
                            />
                        )
                    }
                    lineClassName={(line) => (line.trimStart().startsWith('==>') ? 'font-medium text-foreground' : '')}
                    emptyText={running || starting ? 'Waiting for SSH output...' : 'No log was saved for this run.'}
                    actions={
                        !busy &&
                        !starting && (
                            <>
                                <span aria-hidden className="mx-1 h-4 w-px bg-border" />
                                <Button
                                    type="button"
                                    variant="ghost"
                                    size="icon-sm"
                                    aria-label="Re-run setup"
                                    title="Re-run setup"
                                    onClick={askRun}
                                >
                                    <RotateCcw className="size-3.5" />
                                </Button>
                            </>
                        )
                    }
                />
            )}

            <ConfirmDialog
                open={confirming}
                onClose={() => setConfirming(false)}
                onConfirm={() => {
                    setConfirming(false);
                    void start();
                }}
                {...confirmCopy(server)}
            />
        </>
    );
}
