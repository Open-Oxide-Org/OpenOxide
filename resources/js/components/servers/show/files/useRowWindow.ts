import { type FocusEvent, useCallback, useLayoutEffect, useRef, useState } from 'react';

/** How far past the edges rows are kept ready, in pixels. */
const OVERSCAN = 240;

/** Which of `count` equally tall rows to mount in a scrolling element. State changes only when a row comes or goes. */
export function useRowWindow(count: number, rowHeight: number) {
    const scroller = useRef<HTMLDivElement>(null);
    const [range, setRange] = useState({ first: 0, last: 0 });
    // Its row stays mounted while scrolled away, so keyboard focus is not dropped.
    const [focused, setFocused] = useState<number | null>(null);

    const update = useCallback(() => {
        const element = scroller.current;
        // A hidden tab has no height; keep the rows it will need when it is shown again.
        if (!element || element.clientHeight === 0) return;
        const first = Math.max(0, Math.floor((element.scrollTop - OVERSCAN) / rowHeight));
        const last = Math.ceil((element.scrollTop + element.clientHeight + OVERSCAN) / rowHeight);
        setRange((previous) => (previous.first === first && previous.last === last ? previous : { first, last }));
    }, [rowHeight]);

    useLayoutEffect(() => {
        const element = scroller.current!;
        update();
        element.addEventListener('scroll', update, { passive: true });
        const observer = new ResizeObserver(update);
        observer.observe(element);
        return () => {
            element.removeEventListener('scroll', update);
            observer.disconnect();
        };
    }, [update]);

    const last = Math.min(range.last, count);
    const rows = Array.from({ length: Math.max(0, last - range.first) }, (_, index) => range.first + index);
    if (focused !== null && focused < count) {
        if (focused < range.first) rows.unshift(focused);
        else if (focused >= last) rows.push(focused);
    }

    return {
        scroller,
        /** Row numbers, in order. */
        rows,
        /** Spread on an element around the rows, each of which carries `data-row`. */
        focus: {
            onFocus: (event: FocusEvent) => {
                const row = (event.target as Element).closest<HTMLElement>('[data-row]')?.dataset.row;
                setFocused(row === undefined ? null : Number(row));
            },
            onBlur: () => setFocused(null),
        },
    };
}
