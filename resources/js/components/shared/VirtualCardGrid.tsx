import { type ReactNode, useCallback, useLayoutEffect, useRef, useState } from 'react';
import { revealScrollbar } from '../../lib/revealScrollbar';
import { cn } from '../../lib/utils';

const GRID_CLS = 'grid grid-cols-[repeat(auto-fill,minmax(min(100%,17rem),1fr))] gap-3';
/** A card's usual height, until its row has been measured. */
const ROW_ESTIMATE = 146;
const OVERSCAN = 2;

/** A scrolling card grid that only mounts the rows in view. */
export function VirtualCardGrid<T extends { id: number | string }>({
    items,
    renderItem,
    className,
    gridClassName = GRID_CLS,
}: {
    items: T[];
    renderItem: (item: T) => ReactNode;
    className?: string;
    /** Column and gap rules of each row. */
    gridClassName?: string;
}) {
    const scroller = useRef<HTMLDivElement>(null);
    const probe = useRef<HTMLDivElement>(null);
    const [view, setView] = useState({ top: 0, height: 0, columns: 0, gap: 0 });
    const [heights, setHeights] = useState<Record<string, number>>({});
    // Its row stays mounted while scrolled away, so keyboard focus is not dropped.
    const [focusedId, setFocusedId] = useState<T['id'] | null>(null);
    const rowObserver = useRef<ResizeObserver>(null);

    useLayoutEffect(() => {
        const measure = () => {
            const element = scroller.current!;
            // The browser resolves the column rule, so the rows always agree with the CSS.
            const { gridTemplateColumns, rowGap } = getComputedStyle(probe.current!);
            setView({
                top: element.scrollTop,
                height: element.clientHeight,
                columns: gridTemplateColumns.split(' ').length,
                gap: parseFloat(rowGap) || 0,
            });
        };
        measure();
        const observer = new ResizeObserver(measure);
        observer.observe(scroller.current!);
        return () => observer.disconnect();
    }, []);

    const measureRow = useCallback((row: HTMLDivElement) => {
        rowObserver.current ??= new ResizeObserver((entries) =>
            setHeights((previous) => {
                const next = { ...previous };
                let changed = false;
                for (const { target, borderBoxSize } of entries) {
                    const key = (target as HTMLElement).dataset.row!;
                    const height = borderBoxSize[0].blockSize;
                    if (height > 0 && next[key] !== height) {
                        next[key] = height;
                        changed = true;
                    }
                }
                return changed ? next : previous;
            }),
        );
        rowObserver.current.observe(row);
        return () => rowObserver.current?.unobserve(row);
    }, []);

    const rows: { key: string; items: T[]; top: number; bottom: number }[] = [];
    let total = 0;
    for (let start = 0; view.columns > 0 && start < items.length; start += view.columns) {
        const slice = items.slice(start, start + view.columns);
        const key = slice.map((item) => item.id).join();
        const bottom = total + (heights[key] ?? ROW_ESTIMATE);
        rows.push({ key, items: slice, top: total, bottom });
        total = bottom + view.gap;
    }

    const first = rows.findIndex((row) => row.bottom > view.top);
    const after = rows.findIndex((row) => row.top > view.top + view.height);
    const from = (first < 0 ? rows.length : first) - OVERSCAN;
    const to = (after < 0 ? rows.length : after) + OVERSCAN;
    const mounted = rows.filter(
        (row, index) => (index >= from && index < to) || row.items.some((item) => item.id === focusedId),
    );

    return (
        <div
            ref={scroller}
            data-testid="card-grid-scroll"
            // The negative margin and padding leave room for card shadows and focus rings.
            className={cn(
                'scrollbar-while-scrolling -m-1 min-h-64 flex-1 overflow-y-auto overscroll-contain p-1 pb-6 [overflow-anchor:none] lg:pb-3',
                className,
            )}
            onScroll={(event) => {
                const { scrollTop } = event.currentTarget;
                setView((previous) => ({ ...previous, top: scrollTop }));
                revealScrollbar(event);
            }}
        >
            <div ref={probe} aria-hidden className={gridClassName} />
            <div className="relative animate-in duration-200 fade-in" style={{ height: Math.max(0, total - view.gap) }}>
                {mounted.map((row) => (
                    <div
                        key={row.key}
                        ref={measureRow}
                        data-row={row.key}
                        className={cn(gridClassName, 'absolute inset-x-0')}
                        style={{ top: row.top }}
                    >
                        {row.items.map((item) => (
                            <div
                                key={item.id}
                                className="flex min-w-0 *:w-full"
                                onFocusCapture={() => setFocusedId(item.id)}
                            >
                                {renderItem(item)}
                            </div>
                        ))}
                    </div>
                ))}
            </div>
        </div>
    );
}
