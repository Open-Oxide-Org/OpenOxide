import { ChevronLeft, ChevronRight, Lock, X } from 'lucide-react';
import { type ReactNode, useCallback, useEffect, useRef, useState, type WheelEvent } from 'react';
import { cn } from '../../lib/utils';
import { DOT_CLASS, type DotTone } from '../ui/dot-label';
import { FileTypeIcon } from './FileTypeIcon';

export interface FileTab<Id> {
    id: Id;
    path: string;
    label: string;
    /** Tells apart tabs with the same label. */
    hint?: string;
    modified: boolean;
    locked?: boolean;
    /** Instead of the icon for the file type. */
    icon?: ReactNode;
    /** A dot on the icon, named in the tooltip. */
    status?: { label: string; tone: DotTone };
}

/** The files open in an editor, in one strip that scrolls sideways. */
export function FileTabs<Id extends string | number>({
    tabs,
    active,
    onSelect,
    onClose,
    leading,
    trailing,
    className,
}: {
    tabs: FileTab<Id>[];
    active: Id | null;
    onSelect: (id: Id) => void;
    onClose: (id: Id) => void;
    leading?: ReactNode;
    trailing?: ReactNode;
    className?: string;
}) {
    const stripRef = useRef<HTMLDivElement>(null);
    const [canScrollLeft, setCanScrollLeft] = useState(false);
    const [canScrollRight, setCanScrollRight] = useState(false);

    const updateScroll = useCallback(() => {
        const el = stripRef.current;
        if (!el) return;
        setCanScrollLeft(el.scrollLeft > 0);
        setCanScrollRight(el.scrollLeft + el.clientWidth < el.scrollWidth - 1);
    }, []);

    useEffect(() => {
        const el = stripRef.current;
        if (!el) return;
        updateScroll();
        const observer = new ResizeObserver(updateScroll);
        observer.observe(el);
        return () => observer.disconnect();
    }, [updateScroll, tabs]);

    useEffect(() => {
        if (active === null) return;
        stripRef.current?.querySelector('[aria-selected="true"]')?.parentElement?.scrollIntoView({
            behavior: 'smooth',
            block: 'nearest',
            inline: 'nearest',
        });
    }, [active, tabs.length]);

    // Controls beside the strip come and go, and must not cover the open tab.
    useEffect(() => {
        const el = stripRef.current;
        if (!el) return;
        const observer = new ResizeObserver(() => {
            const tab = el.querySelector('[aria-selected="true"]')?.parentElement?.getBoundingClientRect();
            if (!tab) return;
            const strip = el.getBoundingClientRect();
            if (tab.right > strip.right) el.scrollLeft += Math.min(tab.right - strip.right, tab.left - strip.left);
            else if (tab.left < strip.left) el.scrollLeft += tab.left - strip.left;
        });
        observer.observe(el);
        return () => observer.disconnect();
    }, []);

    const scrollByPage = (direction: -1 | 1) => {
        const el = stripRef.current;
        el?.scrollBy({
            left: direction * Math.max(el.clientWidth * 0.6, 120),
            behavior: 'smooth',
        });
    };

    const onWheel = (event: WheelEvent<HTMLDivElement>) => {
        const el = event.currentTarget;
        if (el.scrollWidth <= el.clientWidth || Math.abs(event.deltaY) <= Math.abs(event.deltaX)) return;
        el.scrollLeft += event.deltaY;
    };

    const arrowClass =
        'flex w-7 shrink-0 max-sm:hidden cursor-pointer items-center justify-center text-muted-foreground hover:bg-muted hover:text-foreground';

    return (
        <div className={cn('relative flex h-9 shrink-0 items-stretch bg-muted/30', className)}>
            <div className="pointer-events-none absolute inset-x-0 bottom-0 h-px bg-border/60" />
            {leading && <div className="flex shrink-0 items-center">{leading}</div>}
            {canScrollLeft && (
                <button
                    type="button"
                    aria-label="Scroll tabs left"
                    onClick={() => scrollByPage(-1)}
                    className={`${arrowClass} border-r border-border/60`}
                >
                    <ChevronLeft className="size-4" />
                </button>
            )}
            <div
                ref={stripRef}
                role="tablist"
                onScroll={updateScroll}
                onWheel={onWheel}
                className="no-scrollbar flex min-w-0 flex-1 overflow-x-auto overflow-y-hidden"
            >
                {tabs.map((tab) => {
                    const current = tab.id === active;
                    const { modified } = tab;
                    return (
                        <div
                            key={tab.id}
                            onAuxClick={(event) => event.button === 1 && onClose(tab.id)}
                            className={`group flex h-full shrink-0 items-center border-r border-r-border/60 pr-1.5 text-[13px] ${
                                current
                                    ? 'relative z-10 bg-card font-medium text-foreground'
                                    : 'text-muted-foreground hover:text-foreground'
                            }`}
                        >
                            <button
                                type="button"
                                role="tab"
                                aria-selected={current}
                                title={tab.status ? `${tab.path} · ${tab.status.label}` : tab.path}
                                onClick={() => onSelect(tab.id)}
                                className="flex h-full cursor-pointer items-center gap-1.5 pr-1.5 pl-3"
                            >
                                <span className="relative">
                                    {tab.icon ?? <FileTypeIcon path={tab.path} />}
                                    {tab.status && (
                                        <span
                                            aria-hidden
                                            className={cn(
                                                'absolute -right-0.5 -bottom-0.5 size-1.5 rounded-full ring-2 ring-card',
                                                DOT_CLASS[tab.status.tone],
                                            )}
                                        />
                                    )}
                                </span>
                                {tab.label}
                                {tab.hint && (
                                    <span className="text-xs font-normal text-muted-foreground">{tab.hint}</span>
                                )}
                                {tab.status && <span className="sr-only">{tab.status.label}</span>}
                                {tab.locked && <Lock aria-label="Locked" className="size-3 opacity-60" />}
                            </button>
                            <button
                                type="button"
                                aria-label={`Close ${tab.path}${modified ? ' (unsaved)' : ''}`}
                                onClick={() => onClose(tab.id)}
                                className="flex size-5 cursor-pointer items-center justify-center rounded hover:bg-muted"
                            >
                                {modified && <span className="size-2 rounded-full bg-current group-hover:hidden" />}
                                <X
                                    className={`size-3.5 ${
                                        modified
                                            ? 'hidden group-hover:block'
                                            : current
                                              ? ''
                                              : 'opacity-0 group-focus-within:opacity-100 group-hover:opacity-100'
                                    }`}
                                />
                            </button>
                        </div>
                    );
                })}
            </div>
            {canScrollRight && (
                <button
                    type="button"
                    aria-label="Scroll tabs right"
                    onClick={() => scrollByPage(1)}
                    className={`${arrowClass} border-l border-border/60`}
                >
                    <ChevronRight className="size-4" />
                </button>
            )}
            {trailing && <div className="flex shrink-0 items-center gap-1.5 px-2">{trailing}</div>}
        </div>
    );
}
