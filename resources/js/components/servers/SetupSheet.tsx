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
import { DotLabel } from '../ui/dot-label';
import { SearchSelect } from '../ui/search-select';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '../ui/sheet';

const MAX_RECONNECTS = 10;
const HISTORY_POLL_MS = 3000;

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

/** `logs` only reads, `ask` opens on the confirmation, `run` was already confirmed. */
export interface SetupRequest {
    server: SetupServer;
    intent: 'logs' | 'ask' | 'run';
    key: number;
}

export function SetupSheet({ request, onClose }: { request: SetupRequest | null; onClose: () => void }) {
    const shown = useRetained(request);

    return (
        <Sheet
            open={!!request}
            onOpenChange={(open) => {
                if (!open) onClose();
            }}
        >
            <SheetContent side="right" className="overflow-hidden p-0 sm:data-[side=right]:max-w-[920px]">
                {shown && <SetupRuns key={shown.key} server={shown.server} intent={shown.intent} />}
            </SheetContent>
        </Sheet>
    );
}

const reloadServers = () => router.reload({ only: ['servers'] });

function SetupRuns({ server, intent }: Omit<SetupRequest, 'key'>) {
    const [runs, setRuns] = useState<SetupRun[] | null>(null);
    const [selected, setSelected] = useState<number | null>(null);
    const [logs, setLogs] = useState('');
    const [problem, setProblem] = useState<string | null>(null);
    const [confirming, setConfirming] = useState(intent === 'ask');
    const [starting, setStarting] = useState(intent === 'run');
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
        void (intent === 'run' ? start() : loadRuns());
    }, [intent, start, loadRuns]);

    useEffect(() => {
        if (!running) return;
        const timer = window.setInterval(() => void loadRuns(), HISTORY_POLL_MS);
        return () => window.clearInterval(timer);
    }, [running, loadRuns]);

    useEffect(() => {
        setLogs('');
        if (selected === null) return;

        let source: EventSource;
        let retry: number | undefined;
        let attempts = 0;

        const follow = () => {
            source = new EventSource(`/servers/${server.id}/setup/stream?setup=${selected}`);
            // A new stream replays the run from its start.
            source.onopen = () => {
                setLogs('');
                setProblem(null);
            };
            source.addEventListener('log', (event) => {
                attempts = 0;
                const { text } = JSON.parse((event as MessageEvent).data) as { text?: string };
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

    const status = run && SETUP_STATUS[run.status];
    const banner = problem ?? (run && !running ? run.message : null);
    const askRun = () => setConfirming(true);

    return (
        <>
            <SheetHeader className="gap-2.5 pr-14">
                <SheetTitle>Setup — {server.name}</SheetTitle>
                <SheetDescription className="font-mono">
                    {server.username}@{server.host}:{server.port}
                </SheetDescription>
            </SheetHeader>

            {run && status && (
                <div className="flex flex-wrap items-center gap-x-4 gap-y-2 border-b border-border px-5 py-2.5 text-xs text-muted-foreground">
                    {runs && runs.length > 1 && (
                        <SearchSelect
                            aria-label="Setup run"
                            className="w-full sm:w-72"
                            searchPlaceholder="Search runs…"
                            value={String(run.id)}
                            onValueChange={(value) => setSelected(Number(value))}
                            options={runs.map((r) =>
                                dotOption(
                                    String(r.id),
                                    `#${r.id} · ${fullDate(r.created_at)}`,
                                    SETUP_STATUS[r.status].tone,
                                    isSettingUp(r),
                                ),
                            )}
                        />
                    )}
                    <DotLabel tone={status.tone} pulse={running} className="text-foreground">
                        {status.label}
                    </DotLabel>
                    <span>{fullDate(run.created_at)}</span>
                    {run.finished_at && (
                        <span className="tabular-nums">Took {formatDuration(run.created_at, run.finished_at)}</span>
                    )}
                </div>
            )}

            {banner && (
                <div
                    className={cn(
                        'mx-5 my-3 rounded-lg border px-3 py-2 text-xs break-words',
                        !problem && run?.status === 'succeeded'
                            ? 'border-success-border bg-success-bg text-success'
                            : 'border-danger-border bg-danger-bg text-danger',
                    )}
                >
                    {banner}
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
                    logs={logs}
                    live={running}
                    className="flex-1"
                    lineClassName={(line) => (line.trimStart().startsWith('==>') ? 'font-medium text-foreground' : '')}
                    emptyText={running || starting ? 'Waiting for SSH output...' : 'No log was saved for this run.'}
                    actions={
                        !busy &&
                        !starting && (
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
                title="Setup Server?"
                description={`This installs Docker, Swarm and the tools OpenOxide needs on "${server.name}" over SSH.`}
                confirmLabel="Setup Server"
                tone="default"
            />
        </>
    );
}
