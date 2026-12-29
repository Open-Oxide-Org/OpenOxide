import { ChevronRight, TextCursorInput } from 'lucide-react';
import { type FormEvent, Fragment, useLayoutEffect, useRef, useState } from 'react';
import { cn } from '../../../../lib/utils';
import { ActionButton } from '../../../services/studio/RowActions';

/** The folder on show as breadcrumbs, or as text to type another one into. */
export function PathBar({ path, onOpen }: { path: string; onOpen: (path: string) => void }) {
    const [typed, setTyped] = useState<string | null>(null);
    const submit = (event: FormEvent) => {
        event.preventDefault();
        const next = typed?.trim();
        setTyped(null);
        if (next) onOpen(next.startsWith('/') ? next : `/${next}`);
    };

    if (typed !== null) {
        return (
            <form onSubmit={submit} className="min-w-0 flex-1">
                <input
                    autoFocus
                    aria-label="Folder path"
                    value={typed}
                    onChange={(event) => setTyped(event.target.value)}
                    onBlur={() => setTyped(null)}
                    onKeyDown={(event) => event.key === 'Escape' && setTyped(null)}
                    spellCheck={false}
                    className="h-7 w-full rounded-md border border-foreground/40 bg-transparent px-2 font-mono text-xs text-foreground outline-none"
                />
            </form>
        );
    }

    return (
        <nav aria-label="Path" className="flex min-w-0 flex-1 items-center gap-0.5">
            <PathTrail path={path} onOpen={onOpen} />
            <ActionButton label="Go to path" onClick={() => setTyped(path)}>
                <TextCursorInput />
            </ActionButton>
        </nav>
    );
}

/** The breadcrumbs alone, kept scrolled to the folder on show. */
export function PathTrail({ path, onOpen }: { path: string; onOpen: (path: string) => void }) {
    const trail = useRef<HTMLDivElement>(null);
    const crumbs = path.split('/').filter(Boolean);

    // On a deep path the folder on show matters more than the root.
    useLayoutEffect(() => {
        if (trail.current) trail.current.scrollLeft = trail.current.scrollWidth;
    }, [path]);

    return (
        <div
            ref={trail}
            className="no-scrollbar flex min-w-0 items-center gap-0.5 overflow-x-auto font-mono text-xs whitespace-nowrap"
        >
            <Crumb label="/" current={crumbs.length === 0} onClick={() => onOpen('/')} />
            {crumbs.map((part, index) => (
                <Fragment key={index}>
                    {index > 0 && <ChevronRight aria-hidden className="size-3 shrink-0 text-muted-foreground/60" />}
                    <Crumb
                        label={part}
                        current={index === crumbs.length - 1}
                        onClick={() => onOpen(`/${crumbs.slice(0, index + 1).join('/')}`)}
                    />
                </Fragment>
            ))}
        </div>
    );
}

function Crumb({ label, current, onClick }: { label: string; current: boolean; onClick: () => void }) {
    return (
        <button
            type="button"
            aria-current={current ? 'location' : undefined}
            onClick={onClick}
            className={cn(
                'shrink-0 cursor-pointer rounded px-1 py-0.5 transition-colors outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset',
                current ? 'font-medium text-foreground' : 'text-muted-foreground',
            )}
        >
            {label}
        </button>
    );
}
