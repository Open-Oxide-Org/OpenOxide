import { Plus, X } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { cn } from '../lib/utils';
import { SlidingGroup } from './ListKit';
import { MAX_TERMINAL_TABS, tabLabel, type TerminalStatus, type TerminalTab } from './terminalTabs';
import { Button } from './ui/button';

export const TERMINAL_STATUS: Record<TerminalStatus, { label: string; dot: string }> = {
    connecting: { label: 'Connecting', dot: 'animate-pulse bg-warning-solid' },
    connected: { label: 'Connected', dot: 'bg-success-solid' },
    closed: { label: 'Session closed', dot: 'bg-neutral-solid' },
    error: { label: 'Failed', dot: 'bg-danger-solid' },
};

/** The open sessions, scrolling sideways under faded edges, with the new-tab button right behind them. */
export function TerminalTabStrip({
    tabs,
    activeId,
    onSelect,
    onClose,
    onOpen,
}: {
    tabs: TerminalTab[];
    activeId: number;
    onSelect: (id: number) => void;
    onClose: (id: number) => void;
    onOpen: () => void;
}) {
    const stripRef = useRef<HTMLDivElement>(null);
    const [fade, setFade] = useState({ left: false, right: false });
    const full = tabs.length >= MAX_TERMINAL_TABS;

    const updateFade = useCallback(() => {
        const el = stripRef.current;
        if (!el) return;
        const left = el.scrollLeft > 1;
        const right = el.scrollLeft + el.clientWidth < el.scrollWidth - 1;
        setFade((prev) => (prev.left === left && prev.right === right ? prev : { left, right }));
    }, []);

    useEffect(() => {
        const el = stripRef.current;
        if (!el) return;
        const reveal = (behavior: ScrollBehavior) => {
            el.querySelector('[aria-selected="true"]')?.scrollIntoView({
                block: 'nearest',
                inline: 'nearest',
                behavior,
            });
            updateFade();
        };
        reveal(window.matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth');
        let observed = false;
        const observer = new ResizeObserver(() => {
            // The first call only reports the current size, and would cut the smooth scroll short.
            if (observed) reveal('instant');
            observed = true;
        });
        observer.observe(el);
        return () => observer.disconnect();
    }, [activeId, tabs.length, updateFade]);

    return (
        // Pressing a control must not blur the shell first: its cursor would blink hollow on every switch.
        <div onMouseDown={(event) => event.preventDefault()} className="flex min-w-0 flex-1 items-center gap-0.5">
            <div
                ref={stripRef}
                onScroll={updateFade}
                onWheel={(event) => {
                    if (Math.abs(event.deltaY) > Math.abs(event.deltaX)) event.currentTarget.scrollLeft += event.deltaY;
                }}
                className={cn(
                    'no-scrollbar min-w-0 scroll-px-2 overflow-x-auto overflow-y-hidden rounded-md sm:scroll-px-6',
                    fade.left && 'mask-l-from-[calc(100%-0.5rem)] sm:mask-l-from-[calc(100%-1.5rem)]',
                    fade.right && 'mask-r-from-[calc(100%-0.5rem)] sm:mask-r-from-[calc(100%-1.5rem)]',
                )}
            >
                <SlidingGroup
                    role="tablist"
                    aria-label="Terminal sessions"
                    activeKey={String(activeId)}
                    pillClassName="bg-foreground/[0.07] dark:bg-foreground/10"
                    className="flex w-max items-center gap-0.5"
                >
                    {tabs.map((tab) => {
                        const current = tab.id === activeId;
                        const label = tabLabel(tab);
                        const status = TERMINAL_STATUS[tab.status];
                        return (
                            <div
                                key={tab.id}
                                role="presentation"
                                data-active={current}
                                onAuxClick={(event) => event.button === 1 && onClose(tab.id)}
                                className="group relative flex shrink-0"
                            >
                                <button
                                    type="button"
                                    role="tab"
                                    aria-selected={current}
                                    title={`${label} · ${status.label}`}
                                    onClick={() => onSelect(tab.id)}
                                    className={cn(
                                        'flex h-7 cursor-pointer items-center gap-1.5 rounded-md pr-6 pl-2 sm:gap-2 sm:pr-6.5 sm:pl-2.5 font-mono text-xs whitespace-nowrap transition-colors duration-200 outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset',
                                        current
                                            ? 'text-foreground'
                                            : 'text-muted-foreground group-hover:text-foreground',
                                    )}
                                >
                                    <span aria-hidden className={cn('size-1.5 shrink-0 rounded-full', status.dot)} />
                                    <span className="flex whitespace-pre">
                                        <span className="max-w-[5ch] truncate sm:max-w-[20ch]">
                                            {tab.composeService ?? tab.shell}
                                        </span>
                                        {` ${tab.id}`}
                                    </span>
                                    <span className="sr-only">{status.label}</span>
                                </button>
                                {/* Invisible rather than transparent, so a tap on a background tab can't close it. */}
                                <button
                                    type="button"
                                    aria-label={`Close ${label}`}
                                    title="Close tab"
                                    onClick={() => onClose(tab.id)}
                                    className={cn(
                                        'absolute top-1 right-1 flex size-5 cursor-pointer items-center justify-center rounded text-muted-foreground outline-none hover:bg-foreground/10 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring',
                                        !current &&
                                            'invisible group-focus-within:visible group-hover:visible max-sm:hidden',
                                    )}
                                >
                                    <X className="size-3" />
                                </button>
                            </div>
                        );
                    })}
                </SlidingGroup>
            </div>
            <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                disabled={full}
                onClick={onOpen}
                aria-label="New tab"
                title={full ? `Tab limit reached (${MAX_TERMINAL_TABS})` : 'New tab'}
                className="text-muted-foreground"
            >
                <Plus />
            </Button>
        </div>
    );
}
