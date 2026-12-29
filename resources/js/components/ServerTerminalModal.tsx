import type { Terminal } from '@xterm/xterm';
import { Eraser, Maximize2, Minimize2, RotateCw, Terminal as TerminalIcon, X } from 'lucide-react';
import {
    useCallback,
    useEffect,
    useRef,
    useState,
    type CSSProperties,
    type PointerEvent as ReactPointerEvent,
} from 'react';
import { Button } from './ui/button';
import { SearchSelect } from './ui/search-select';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from './ui/sheet';
import { ServiceIcon } from './shared/ServiceIcon';
import { cn } from '../lib/utils';
import { ConfirmDialog, SlidingGroup } from './ListKit';
import { TerminalPane } from './TerminalPane';
import { TERMINAL_STATUS, TerminalTabStrip } from './TerminalTabStrip';
import {
    activeTab,
    closeTab,
    initialTabs,
    openTab,
    tabLabel,
    type TerminalStatus,
    type TerminalTab,
    type TerminalTransport,
    TRANSPORT_LABEL,
    updateTab,
} from './terminalTabs';

export interface ServerTarget {
    id: number;
    name: string;
    host: string;
    port: number;
    username: string;
}

export interface ContainerTarget {
    /** `docker`: any container on the server, by its Docker ID. Otherwise a service, by its panel ID. */
    source?: 'service' | 'docker';
    id: number | string;
    name: string;
    containerName: string;
    /** The services of a compose stack; empty for anything else. */
    composeServices?: string[];
    /** Compose service name → image reference, for rendering container icons. */
    composeImages?: Record<string, string>;
    /** The compose service to open first. */
    composeService?: string;
    /** The running tasks of a Swarm service, one shell each; the first is opened. */
    swarmTasks?: { id: string; label: string }[];
}

const DEFAULT_WIDTH = 920;
const MIN_WIDTH = 480;
const WIDTH_KEY = 'terminal-sheet-width';
// The sheet floats 0.75rem (12px) off the right edge; keep the same gap on the left.
const VIEWPORT_GAP = 24;

const clampWidth = (w: number) =>
    Math.round(Math.min(Math.max(w, MIN_WIDTH), Math.max(MIN_WIDTH, window.innerWidth - VIEWPORT_GAP)));

function storedWidth() {
    const saved = Number(window.localStorage.getItem(WIDTH_KEY));
    return saved > 0 ? clampWidth(saved) : DEFAULT_WIDTH;
}

function useResizableWidth() {
    const [width, setWidth] = useState(storedWidth);
    const [dragging, setDragging] = useState(false);
    const widthRef = useRef(width);
    widthRef.current = width;

    const startDrag = useCallback((event: ReactPointerEvent) => {
        if (event.button !== 0) return;
        event.preventDefault();
        setDragging(true);

        const onMove = (e: PointerEvent) => setWidth(clampWidth(window.innerWidth - VIEWPORT_GAP / 2 - e.clientX));
        const stop = () => {
            window.removeEventListener('pointermove', onMove);
            window.removeEventListener('pointerup', stop);
            window.removeEventListener('pointercancel', stop);
            document.body.style.userSelect = '';
            setDragging(false);
            window.localStorage.setItem(WIDTH_KEY, String(widthRef.current));
        };
        document.body.style.userSelect = 'none';
        window.addEventListener('pointermove', onMove);
        window.addEventListener('pointerup', stop);
        window.addEventListener('pointercancel', stop);
    }, []);

    const reset = useCallback(() => {
        setWidth(DEFAULT_WIDTH);
        window.localStorage.removeItem(WIDTH_KEY);
    }, []);

    return { width, dragging, startDrag, reset };
}

export function ServerTerminalModal({
    server,
    container,
    onClose,
}: {
    server: ServerTarget | null;
    container?: ContainerTarget | null;
    onClose: () => void;
}) {
    const key = server ? `${server.id}:${container?.id ?? 'host'}:${container?.composeService ?? ''}` : null;
    const [shown, setShown] = useState<{
        key: string;
        server: ServerTarget;
        container: ContainerTarget | null;
    } | null>(null);
    // Keep the last target so the sheet content survives its slide-out after the caller clears it.
    if (server && key && shown?.key !== key) {
        setShown({ key, server, container: container ?? null });
    }

    // The lazy chunk mounts this already "open"; let one closed frame paint first so the first open slides in too.
    const [ready, setReady] = useState(false);
    useEffect(() => {
        const timer = window.setTimeout(() => setReady(true), 50);
        return () => window.clearTimeout(timer);
    }, []);

    const [expanded, setExpanded] = useState(false);
    const { width, dragging, startDrag, reset } = useResizableWidth();
    const [confirmClose, setConfirmClose] = useState(false);

    // Closing drops the live shell, so every close path asks first; Escape belongs to the shell (vim, nano, …).
    const requestClose = () => setConfirmClose(true);

    return (
        <>
            <Sheet
                open={server !== null && ready}
                onOpenChange={(open, details) => {
                    if (open) return;
                    if (details.reason === 'escape-key') return;
                    requestClose();
                }}
            >
                <SheetContent
                    side="right"
                    showCloseButton={false}
                    style={{ '--terminal-w': `${width}px` } as CSSProperties}
                    className={cn(
                        'w-full gap-0 overflow-hidden max-sm:data-[side=right]:inset-y-1.5 max-sm:data-[side=right]:right-1.5 max-sm:data-[side=right]:max-h-[calc(100dvh-0.75rem)] max-sm:data-[side=right]:w-[calc(100%-0.75rem)] transition-[translate,opacity,width] duration-300 ease-[cubic-bezier(0.32,0.72,0,1)] motion-reduce:transition-none sm:data-[side=right]:max-w-[calc(100vw-1.5rem)]',
                        expanded
                            ? 'sm:data-[side=right]:w-[calc(100vw-1.5rem)]'
                            : 'sm:data-[side=right]:w-(--terminal-w)',
                        // Live width changes must not be eased; the slide animation returns once the drag ends.
                        dragging && 'transition-none select-none',
                    )}
                >
                    {!expanded && (
                        <div
                            role="separator"
                            aria-orientation="vertical"
                            aria-label="Resize terminal"
                            title="Drag to resize · double-click to reset"
                            onPointerDown={startDrag}
                            onDoubleClick={reset}
                            className="group absolute inset-y-0 left-0 z-20 hidden w-2 cursor-ew-resize touch-none sm:block"
                        >
                            <span
                                className={cn(
                                    'absolute inset-y-0 left-0 w-0.5 bg-transparent transition-colors group-hover:bg-border',
                                    dragging && 'bg-primary group-hover:bg-primary',
                                )}
                            />
                        </div>
                    )}
                    {shown && (
                        <TerminalSession
                            key={shown.key}
                            server={shown.server}
                            container={shown.container}
                            expanded={expanded}
                            onToggleExpanded={() => setExpanded((v) => !v)}
                            onClose={requestClose}
                        />
                    )}
                </SheetContent>
            </Sheet>
            <ConfirmDialog
                open={confirmClose}
                onClose={() => setConfirmClose(false)}
                onConfirm={() => {
                    setConfirmClose(false);
                    onClose();
                }}
                title="Close terminal?"
                description="Are you sure you want to close this terminal session? The shell will be disconnected."
                confirmLabel="Close terminal"
                tone="destructive"
            />
        </>
    );
}

function TerminalSession({
    server,
    container,
    expanded,
    onToggleExpanded,
    onClose,
}: {
    server: ServerTarget;
    container: ContainerTarget | null;
    expanded: boolean;
    onToggleExpanded: () => void;
    onClose: () => void;
}) {
    const composeServices = container?.composeServices ?? [];
    const swarmTasks = container?.swarmTasks ?? [];
    const [session, setSession] = useState(() =>
        initialTabs({
            shell: 'bash',
            composeService: container?.composeService ?? composeServices[0],
            taskId: swarmTasks[0]?.id,
        }),
    );
    const terminals = useRef(new Map<number, Terminal>());

    const tab = activeTab(session);
    const { shell, composeService, taskId, status, transport, error: errorMsg } = tab;
    const patch = (values: Partial<TerminalTab>) => setSession((s) => updateTab(s, s.activeId, values));

    const onStatus = useCallback((id: number, status: TerminalStatus, error?: string) => {
        setSession((s) => {
            const current = s.tabs.find((t) => t.id === id);
            // A failed socket also closes; the failure is what the user needs to see.
            if (!current || (status === 'closed' && current.status === 'error')) return s;
            // A new attempt may be carried differently from the last one.
            const reset = status === 'connecting' ? { transport: null } : {};
            return updateTab(s, id, { status, error: error ?? null, ...reset });
        });
    }, []);
    const onTransport = useCallback((id: number, transport: TerminalTransport) => {
        setSession((s) => updateTab(s, id, { transport }));
    }, []);
    const onTerminal = useCallback((id: number, term: Terminal | null) => {
        if (term) terminals.current.set(id, term);
        else terminals.current.delete(id);
    }, []);

    const state = TERMINAL_STATUS[status];
    const ended = status === 'closed' || status === 'error';
    const reconnect = () => patch({ attempt: tab.attempt + 1 });
    const focusActive = () => terminals.current.get(tab.id)?.focus();
    const close = (id: number) => {
        if (session.tabs.length === 1) return onClose();
        setSession((s) => closeTab(s, id));
        if (id !== tab.id) focusActive();
    };

    const title = container ? container.name : server.name;
    const target = `${server.username}@${server.host}:${server.port}`;
    // The host service runs as root; only SSH logs in as the server's user.
    const hostTarget = transport === 'agent' ? `root@${server.host}` : transport ? target : server.host;

    return (
        <>
            <SheetHeader className="gap-0 border-b border-border px-3 pt-3.5 pb-3 sm:px-5">
                <div className="flex items-center gap-3">
                    <div className="flex size-9 shrink-0 items-center justify-center rounded-lg border border-border bg-background text-foreground">
                        <TerminalIcon className="size-4" />
                    </div>
                    <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-2">
                            <SheetTitle className="truncate text-[15px] leading-5">{title}</SheetTitle>
                            <span
                                role="status"
                                className="inline-flex shrink-0 items-center gap-1.5 text-[11px] font-medium text-muted-foreground"
                            >
                                <span className={cn('size-1.5 rounded-full', state.dot)} />
                                {state.label}
                                {transport && ` · ${TRANSPORT_LABEL[transport]}`}
                            </span>
                        </div>
                        <SheetDescription className="truncate font-mono text-xs">
                            {container
                                ? `${composeService ? `compose service ${composeService}` : `docker exec -it ${container.containerName}`} · ${target}`
                                : `Host shell · ${hostTarget}`}
                        </SheetDescription>
                    </div>
                    <Button
                        type="button"
                        variant="ghost"
                        size="icon-sm"
                        onClick={onToggleExpanded}
                        aria-label={expanded ? 'Restore terminal' : 'Expand terminal'}
                        title={expanded ? 'Restore terminal' : 'Expand terminal'}
                        className="hidden sm:inline-flex"
                    >
                        {expanded ? <Minimize2 /> : <Maximize2 />}
                    </Button>
                    <Button type="button" variant="ghost" size="icon-sm" onClick={onClose} aria-label="Close terminal">
                        <X />
                    </Button>
                </div>
            </SheetHeader>

            <div className="flex h-11 shrink-0 items-center gap-2 border-b border-border px-3 sm:gap-3 sm:px-5">
                <TerminalTabStrip
                    tabs={session.tabs}
                    activeId={tab.id}
                    onSelect={(id) => {
                        setSession((s) => ({ ...s, activeId: id }));
                        if (id === tab.id) focusActive();
                    }}
                    onClose={close}
                    onOpen={() => setSession(openTab)}
                />
                {swarmTasks.length > 0 && (
                    <SearchSelect
                        aria-label="Replica"
                        className="h-7 w-24 shrink-0 rounded-md border-border bg-transparent px-2.5 font-mono text-xs shadow-none hover:bg-muted/60 data-popup-open:bg-muted/60 sm:w-48"
                        searchPlaceholder="Search replicas…"
                        value={taskId ?? ''}
                        onValueChange={(taskId) => patch({ taskId })}
                        searchable
                        options={swarmTasks.map((task) => ({
                            value: task.id,
                            label: task.label,
                        }))}
                    />
                )}
                {composeServices.length > 0 && (
                    <SearchSelect
                        aria-label="Container"
                        className="h-7 w-auto shrink-0 gap-1 rounded-md border-border bg-transparent px-2 max-sm:[&_.truncate]:hidden sm:w-40 sm:gap-2 sm:px-2.5 font-mono text-xs shadow-none hover:bg-muted/60 data-popup-open:bg-muted/60"
                        searchPlaceholder="Search containers…"
                        value={composeService ?? ''}
                        onValueChange={(composeService) => patch({ composeService })}
                        searchable
                        options={composeServices.map((name) => ({
                            value: name,
                            label: name,
                            icon: (
                                <ServiceIcon
                                    key={name}
                                    service={{
                                        kind: 'compose',
                                        name,
                                        image: container?.composeImages?.[name],
                                    }}
                                    className="size-4"
                                />
                            ),
                        }))}
                    />
                )}
                <SlidingGroup
                    role="group"
                    aria-label="Shell"
                    activeKey={shell}
                    pillClassName="rounded-[5px] bg-card shadow-[0_1px_1.5px_rgba(0,0,0,0.12)]"
                    className="inline-flex h-7 shrink-0 items-center rounded-md border border-border bg-muted/50 p-0.5 font-mono text-xs"
                >
                    {(['bash', 'sh'] as const).map((s) => (
                        <button
                            key={s}
                            type="button"
                            aria-pressed={shell === s}
                            data-active={shell === s}
                            onClick={() => patch({ shell: s })}
                            className={cn(
                                'relative z-10 h-full cursor-pointer rounded-[5px] px-1.5 transition-colors duration-200 outline-none focus-visible:ring-2 focus-visible:ring-ring sm:px-2.5',
                                shell === s
                                    ? 'font-medium text-foreground'
                                    : 'text-muted-foreground hover:text-foreground',
                            )}
                        >
                            {s}
                        </button>
                    ))}
                </SlidingGroup>
                <div className="flex shrink-0 items-center gap-0.5 text-muted-foreground">
                    <Button
                        type="button"
                        variant="ghost"
                        size="icon-sm"
                        onClick={() => {
                            terminals.current.get(tab.id)?.clear();
                            focusActive();
                        }}
                        aria-label="Clear terminal"
                        title="Clear terminal"
                    >
                        <Eraser />
                    </Button>
                    <Button
                        type="button"
                        variant="ghost"
                        size="icon-sm"
                        onClick={reconnect}
                        aria-label="New session"
                        title="New session in this tab"
                    >
                        <RotateCw />
                    </Button>
                </div>
            </div>

            {errorMsg && (
                <div role="alert" className="border-b border-danger-border bg-danger-bg px-5 py-2 text-xs text-danger">
                    {errorMsg}
                </div>
            )}

            <div className="relative min-h-0 flex-1 bg-background">
                {session.tabs.map((t) => (
                    <TerminalPane
                        key={t.id}
                        server={server}
                        container={container}
                        tab={t}
                        label={tabLabel(t)}
                        active={t.id === tab.id}
                        expanded={expanded}
                        onStatus={onStatus}
                        onTransport={onTransport}
                        onTerminal={onTerminal}
                    />
                ))}
            </div>

            {ended && (
                <div className="flex items-center justify-between gap-3 border-t border-border bg-muted/30 px-5 py-2.5 text-xs text-muted-foreground">
                    <span>The shell is no longer attached.</span>
                    <Button type="button" size="xs" onClick={reconnect}>
                        <RotateCw />
                        Reconnect
                    </Button>
                </div>
            )}
        </>
    );
}
