import { FitAddon } from '@xterm/addon-fit';
import { type ITheme, Terminal } from '@xterm/xterm';
import '@xterm/xterm/css/xterm.css';
import { useEffect, useRef } from 'react';
import { csrfToken } from '../lib/csrfToken';
import { cn } from '../lib/utils';
import type { ContainerTarget, ServerTarget } from './ServerTerminalModal';
import type { TerminalStatus, TerminalTab, TerminalTransport } from './terminalTabs';

// xterm's default ANSI colors assume a dark background; yellow and white vanish on a light one.
const LIGHT_ANSI = {
    black: '#171717',
    red: '#c4232b',
    green: '#1f7a34',
    yellow: '#8a5a00',
    blue: '#0060d1',
    magenta: '#8e2fb0',
    cyan: '#0f7280',
    white: '#6e6e6e',
    brightBlack: '#525252',
    brightRed: '#d93036',
    brightGreen: '#28883d',
    brightYellow: '#9a6700',
    brightBlue: '#0070f3',
    brightMagenta: '#a23dc7',
    brightCyan: '#13808f',
    brightWhite: '#404040',
};

function terminalTheme(surface: HTMLElement): ITheme {
    const { color, backgroundColor } = getComputedStyle(surface);
    const dark = document.documentElement.classList.contains('dark');

    return {
        ...(dark ? {} : LIGHT_ANSI),
        background: backgroundColor,
        foreground: color,
        cursor: color,
        cursorAccent: backgroundColor,
        selectionBackground: 'rgba(128, 128, 128, 0.3)',
    };
}

/** One tab's xterm and PTY. It stays mounted while another tab is shown, so the session and its output survive. */
export function TerminalPane({
    server,
    container,
    tab,
    label,
    active,
    expanded,
    onStatus,
    onTransport,
    onTerminal,
}: {
    server: ServerTarget;
    container: ContainerTarget | null;
    tab: TerminalTab;
    label: string;
    active: boolean;
    expanded: boolean;
    onStatus: (id: number, status: TerminalStatus, error?: string) => void;
    onTransport: (id: number, transport: TerminalTransport) => void;
    onTerminal: (id: number, term: Terminal | null) => void;
}) {
    const containerRef = useRef<HTMLDivElement | null>(null);
    const termRef = useRef<Terminal | null>(null);
    const fitRef = useRef<FitAddon | null>(null);
    const activeRef = useRef(active);
    activeRef.current = active;

    const { id, shell, composeService, taskId, attempt } = tab;
    const serverId = server.id;
    const containerId = container?.id;

    useEffect(() => {
        // No refit: a background pane keeps its size, and its ResizeObserver, so it is already right.
        if (active) termRef.current?.focus();
    }, [active]);

    // Refit once the width transition (300ms) has fully settled.
    useEffect(() => {
        const timer = window.setTimeout(() => {
            if (containerRef.current && containerRef.current.clientWidth > 0) fitRef.current?.fit();
        }, 320);
        return () => window.clearTimeout(timer);
    }, [expanded]);

    useEffect(() => {
        if (!containerRef.current) return;

        let cancelled = false;
        let ws: WebSocket | null = null;

        onStatus(id, 'connecting');

        const surface = containerRef.current.parentElement!;
        const term = new Terminal({
            cursorBlink: true,
            fontSize: 13,
            lineHeight: 1.2,
            fontFamily: "'Geist Mono', ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace",
            theme: terminalTheme(surface),
        });
        termRef.current = term;
        onTerminal(id, term);
        const fit = new FitAddon();
        term.loadAddon(fit);
        fitRef.current = fit;
        term.open(containerRef.current);
        const safeFit = () => {
            if (containerRef.current && containerRef.current.clientWidth > 0) fit.fit();
        };
        safeFit();
        // The sheet is still sliding in on first paint; refit once it settles.
        const settle = window.setTimeout(safeFit, 350);
        const sheet = surface.closest<HTMLElement>('[data-slot="sheet-content"]');
        const onSheetTransitionEnd = (event: TransitionEvent) => {
            if (event.target === sheet && (event.propertyName === 'width' || event.propertyName === 'max-width'))
                safeFit();
        };
        sheet?.addEventListener('transitionend', onSheetTransitionEnd);
        if (activeRef.current) term.focus();

        const encoder = new TextEncoder();
        const dataSub = term.onData((data) => {
            if (ws && ws.readyState === WebSocket.OPEN) {
                ws.send(encoder.encode(data));
            }
        });
        const resizeSub = term.onResize(({ cols, rows }) => {
            if (ws && ws.readyState === WebSocket.OPEN) {
                ws.send(JSON.stringify({ type: 'resize', cols, rows }));
            }
        });

        const resizeObserver = new ResizeObserver(safeFit);
        resizeObserver.observe(containerRef.current);
        const themeObserver = new MutationObserver(() => {
            term.options.theme = terminalTheme(surface);
        });
        themeObserver.observe(document.documentElement, {
            attributeFilter: ['class', 'data-palette'],
        });

        void (async () => {
            try {
                const endpoint = !container
                    ? `/servers/${server.id}/terminal`
                    : container.source === 'docker'
                      ? `/servers/${server.id}/docker/containers/${encodeURIComponent(container.id)}/terminal`
                      : `/services/${container.id}/terminal`;
                const res = await fetch(endpoint, {
                    method: 'POST',
                    headers: {
                        'Content-Type': 'application/json',
                        Accept: 'application/json',
                        'X-XSRF-TOKEN': csrfToken(),
                    },
                    body: JSON.stringify({
                        cols: term.cols,
                        rows: term.rows,
                        shell,
                        service_name: composeService,
                        task_id: taskId,
                    }),
                });
                const json = (await res.json()) as {
                    ticket?: string;
                    transport?: TerminalTransport;
                    message?: string;
                };
                if (cancelled) return;
                if (!res.ok || !json.ticket) {
                    onStatus(
                        id,
                        'error',
                        json.message ||
                            (container ? 'Failed to start container terminal' : 'Failed to start SSH terminal'),
                    );
                    return;
                }

                if (json.transport) onTransport(id, json.transport);

                const scheme = window.location.protocol === 'https:' ? 'wss' : 'ws';
                const wsUrl = `${scheme}://${window.location.host}/ws/terminal?ticket=${encodeURIComponent(json.ticket)}`;
                ws = new WebSocket(wsUrl);
                ws.binaryType = 'arraybuffer';

                ws.onopen = () => {
                    if (!cancelled) {
                        onStatus(id, 'connected');
                        if (activeRef.current) term.focus();
                    }
                };

                ws.onmessage = (event) => {
                    if (event.data instanceof ArrayBuffer) {
                        term.write(new Uint8Array(event.data));
                    } else if (typeof event.data === 'string') {
                        term.write(event.data);
                    }
                };

                ws.onclose = () => {
                    if (!cancelled) {
                        onStatus(id, 'closed');
                    }
                };

                ws.onerror = () => {
                    if (!cancelled) {
                        onStatus(id, 'error', 'Terminal WebSocket connection failed');
                    }
                };
            } catch (err) {
                if (!cancelled) {
                    onStatus(id, 'error', err instanceof Error ? err.message : 'Connection failed');
                }
            }
        })();

        return () => {
            cancelled = true;
            window.clearTimeout(settle);
            sheet?.removeEventListener('transitionend', onSheetTransitionEnd);
            resizeObserver.disconnect();
            themeObserver.disconnect();
            termRef.current = null;
            onTerminal(id, null);
            dataSub.dispose();
            resizeSub.dispose();
            ws?.close();
            term.dispose();
        };
        // Keyed on the id so a page reload handing us a fresh object doesn't drop the session.
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [serverId, containerId, composeService, taskId, shell, attempt]);

    // The padding sits outside the xterm mount node: FitAddon would count it as usable rows.
    return (
        <div
            role="tabpanel"
            aria-label={label}
            className={cn(
                'absolute inset-0 bg-background py-3 pr-2 pl-4 text-foreground motion-reduce:transition-none',
                // The incoming pane fades in over the outgoing one, which stays opaque until covered, so nothing dips.
                active
                    ? 'z-10 transition-opacity duration-150 ease-out starting:opacity-0'
                    : 'pointer-events-none invisible opacity-0 transition-[opacity,visibility] delay-150 duration-0 motion-reduce:delay-0',
            )}
        >
            <div ref={containerRef} className="h-full w-full overflow-hidden" />
        </div>
    );
}
