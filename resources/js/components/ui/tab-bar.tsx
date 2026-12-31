import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { cn } from '../../lib/utils';

/** Segmented control whose pill glides between tabs on the compositor (transform) instead of snapping. */
export function TabBar<T extends string>({
    tabs,
    current,
    onSelect,
    size = 'default',
}: {
    tabs: { id: T; label: string; count?: number }[];
    current: T;
    onSelect: (id: T) => void;
    /** `sm` is as tall as a small button. */
    size?: 'default' | 'sm';
}) {
    const refs = useRef(new Map<T, HTMLButtonElement>());
    const [pill, setPill] = useState<{ x: number; w: number } | null>(null);
    const measured = useRef(false);
    const [animate, setAnimate] = useState(false);

    useLayoutEffect(() => {
        const el = refs.current.get(current);
        if (!el) return;
        // A bar that is hidden has no size, so it is measured again once shown or resized.
        const measure = () => {
            const { offsetLeft: x, offsetWidth: w } = el;
            setPill((pill) => (w === 0 ? null : pill?.x === x && pill.w === w ? pill : { x, w }));
        };
        measure();
        const observer = new ResizeObserver(measure);
        observer.observe(el);
        return () => observer.disconnect();
    }, [current, tabs.length, tabs.map((t) => t.count).join()]);

    useEffect(() => {
        if (pill && !measured.current) {
            measured.current = true;
            requestAnimationFrame(() => setAnimate(true));
        }
    }, [pill]);

    return (
        <div
            role="tablist"
            className={cn(
                'relative flex w-fit gap-1 rounded-lg border border-border bg-card',
                size === 'sm' ? 'p-px' : 'p-[3px]',
            )}
        >
            {pill && (
                <span
                    aria-hidden
                    className={cn(
                        'pointer-events-none absolute left-0 h-7 rounded-md bg-muted will-change-transform motion-reduce:transition-none',
                        size === 'sm' ? 'top-px' : 'top-[3px]',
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
                        'relative z-10 flex h-7 shrink-0 cursor-pointer items-center gap-1.5 whitespace-nowrap rounded-md px-3 text-[13px] font-medium transition-colors duration-200 outline-none focus-visible:ring-2 focus-visible:ring-ring/40',
                        size === 'sm' && 'max-sm:px-2',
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
