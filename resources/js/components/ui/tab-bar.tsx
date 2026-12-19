import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { cn } from '../../lib/utils';

/** Segmented control whose pill glides between tabs on the compositor (transform) instead of snapping. */
export function TabBar<T extends string>({
    tabs,
    current,
    onSelect,
}: {
    tabs: { id: T; label: string; count?: number }[];
    current: T;
    onSelect: (id: T) => void;
}) {
    const refs = useRef(new Map<T, HTMLButtonElement>());
    const [pill, setPill] = useState<{ x: number; w: number } | null>(null);
    const measured = useRef(false);
    const [animate, setAnimate] = useState(false);

    useLayoutEffect(() => {
        const el = refs.current.get(current);
        if (el) setPill({ x: el.offsetLeft, w: el.offsetWidth });
    }, [current, tabs.length, tabs.map((t) => t.count).join()]);

    useEffect(() => {
        if (pill && !measured.current) {
            measured.current = true;
            requestAnimationFrame(() => setAnimate(true));
        }
    }, [pill]);

    return (
        <div role="tablist" className="relative flex w-fit gap-1 rounded-lg bg-muted p-1">
            {pill && (
                <span
                    aria-hidden
                    className={cn(
                        'pointer-events-none absolute top-1 left-0 h-7 rounded-md bg-background shadow-sm ring-1 ring-foreground/5 will-change-transform motion-reduce:transition-none',
                        animate && 'transition-[transform,width] duration-250 ease-[cubic-bezier(0.32,0.72,0,1)]',
                    )}
                    style={{ width: pill.w, transform: `translate3d(${pill.x}px,0,0)` }}
                />
            )}
            {tabs.map(({ id, label, count }) => (
                <button
                    key={id}
                    ref={(el) => {
                        if (el) refs.current.set(id, el);
                        else refs.current.delete(id);
                    }}
                    type="button"
                    role="tab"
                    aria-selected={current === id}
                    onClick={() => onSelect(id)}
                    className={cn(
                        'relative z-10 flex h-7 cursor-pointer items-center gap-1.5 rounded-md px-3 text-[13px] font-medium transition-colors duration-200 outline-none focus-visible:ring-2 focus-visible:ring-ring/40',
                        current === id ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
                    )}
                >
                    {label}
                    {count !== undefined && count > 0 && (
                        <span className="text-xs text-muted-foreground tabular-nums">{count}</span>
                    )}
                </button>
            ))}
        </div>
    );
}
