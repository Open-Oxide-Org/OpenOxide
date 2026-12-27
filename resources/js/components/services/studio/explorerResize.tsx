import { ChevronsLeftRight, ChevronsRightLeft } from 'lucide-react';
import { type KeyboardEvent, type PointerEvent, useEffect, useRef, useState } from 'react';
import { cn } from '../../../lib/utils';

const DEFAULT_WIDTH = 256;
const WIDE_WIDTH = 420;
const MIN_WIDTH = 220;
const MAX_WIDTH = 560;
const KEY_STEP = 16;

const clamp = (width: number) => Math.round(Math.min(Math.max(width, MIN_WIDTH), MAX_WIDTH));

function storedWidth(storageKey: string) {
    try {
        const saved = Number(window.localStorage.getItem(storageKey));
        return saved > 0 ? clamp(saved) : DEFAULT_WIDTH;
    } catch {
        return DEFAULT_WIDTH;
    }
}

export function useExplorerWidth(storageKey = 'studio-explorer-width') {
    const [width, setWidth] = useState(() => storedWidth(storageKey));
    const resize = (next: number) => {
        const clamped = clamp(next);
        setWidth(clamped);
        try {
            window.localStorage.setItem(storageKey, String(clamped));
        } catch {
            // Storage is blocked or full; the width still holds for this visit.
        }
    };
    return { width, resize, reset: () => resize(DEFAULT_WIDTH) };
}

type ExplorerWidth = ReturnType<typeof useExplorerWidth>;

export function ExplorerWidthToggle({ width, resize, reset }: ExplorerWidth) {
    const wide = width > DEFAULT_WIDTH;
    const label = wide ? 'Restore explorer width' : 'Widen explorer';
    const Icon = wide ? ChevronsRightLeft : ChevronsLeftRight;

    return (
        <button
            type="button"
            className="hidden w-9 shrink-0 cursor-pointer items-center justify-center border-l border-border/60 text-muted-foreground transition-colors outline-none hover:bg-muted/60 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset lg:flex"
            aria-label={label}
            title={label}
            onClick={() => (wide ? reset() : resize(WIDE_WIDTH))}
        >
            <Icon className="size-3.5" />
        </button>
    );
}

/** Straddles the explorer's right border; stacked layouts have no width to drag. */
export function ExplorerResizeHandle({
    width,
    resize,
    reset,
    className = 'hidden lg:block',
}: ExplorerWidth & { className?: string }) {
    const origin = useRef({ x: 0, width: 0 });
    /** Where the drag has got to. It goes straight to the DOM, and into React only once, on release. */
    const drag = useRef<{ next: number | null; frame: number }>({ next: null, frame: 0 });
    const [dragging, setDragging] = useState(false);
    useEffect(() => () => cancelAnimationFrame(drag.current.frame), []);

    const paint = (handle: HTMLElement) => {
        drag.current.frame = 0;
        const { next } = drag.current;
        const aside = handle.parentElement?.previousElementSibling;
        if (next === null || !(aside instanceof HTMLElement)) return;
        aside.style.setProperty('--explorer-w', `${next}px`);
        handle.setAttribute('aria-valuenow', String(next));
    };
    const release = (event: PointerEvent<HTMLDivElement>) => {
        setDragging(false);
        cancelAnimationFrame(drag.current.frame);
        paint(event.currentTarget);
        if (drag.current.next !== null) resize(drag.current.next);
        drag.current.next = null;
    };

    const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
        if (event.button !== 0) return;
        event.preventDefault();
        event.currentTarget.setPointerCapture(event.pointerId);
        // The rendered width, which a narrow frame may hold below the chosen one.
        const rendered = event.currentTarget.parentElement?.previousElementSibling?.getBoundingClientRect().width;
        origin.current = { x: event.clientX, width: rendered ?? width };
        setDragging(true);
    };
    const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
        const handle = event.currentTarget;
        if (!handle.hasPointerCapture(event.pointerId)) return;
        drag.current.next = clamp(origin.current.width + event.clientX - origin.current.x);
        drag.current.frame ||= requestAnimationFrame(() => paint(handle));
    };
    const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
        const next = {
            ArrowLeft: width - KEY_STEP,
            ArrowRight: width + KEY_STEP,
            Home: MIN_WIDTH,
            End: MAX_WIDTH,
        }[event.key];
        if (next === undefined) return;
        event.preventDefault();
        resize(next);
    };

    return (
        <div className={cn('relative z-10 w-0 shrink-0', className)}>
            <div
                role="separator"
                aria-orientation="vertical"
                aria-label="Resize explorer"
                aria-valuenow={width}
                aria-valuemin={MIN_WIDTH}
                aria-valuemax={MAX_WIDTH}
                tabIndex={0}
                title="Drag to resize, double-click to reset"
                onPointerDown={onPointerDown}
                onPointerMove={onPointerMove}
                onLostPointerCapture={release}
                onDoubleClick={reset}
                onKeyDown={onKeyDown}
                className="group absolute inset-y-0 -left-1 flex w-2 cursor-col-resize touch-none justify-center outline-none select-none"
            >
                <span
                    className={cn(
                        'h-full w-0.5 transition-colors group-hover:bg-foreground/30 group-focus-visible:bg-ring',
                        dragging && 'bg-ring group-hover:bg-ring',
                    )}
                />
            </div>
        </div>
    );
}
