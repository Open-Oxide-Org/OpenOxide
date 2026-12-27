import { Link } from '@inertiajs/react';
import { Check, Copy } from 'lucide-react';
import { Fragment, type ReactNode, useEffect, useState } from 'react';
import { copyText } from '../lib/clipboard';
import { toast } from '../lib/toast';
import { cn } from '../lib/utils';
import { Button } from './ui/button';

/** A level above the current one: a page of its own, or a view this page can return to. */
type Parent = { label: string } & ({ href: string } | { onBack: () => void });

const PARENT =
    'cursor-pointer rounded-sm text-muted-foreground transition-colors outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50';

/** The header while drilled into one item: the levels it came from, which lead back, then the item. */
export function DrillTitle({
    parents,
    name,
    detail,
    copy,
    action,
}: {
    parents: Parent[];
    name: string;
    detail: ReactNode;
    /** Set to offer this value on the clipboard. */
    copy?: string;
    action?: ReactNode;
}) {
    const [copied, setCopied] = useState(false);

    useEffect(() => {
        if (!copied) return;
        const timer = window.setTimeout(() => setCopied(false), 1500);
        return () => window.clearTimeout(timer);
    }, [copied]);

    return (
        <div className="flex shrink-0 flex-wrap items-end justify-between gap-x-4 gap-y-2 pb-1">
            <div className="min-w-[min(100%,16rem)] flex-1">
                <nav aria-label="Location" className="flex min-w-0 items-center gap-2 text-xl/7 tracking-[-0.02em]">
                    {parents.map((parent, index) => {
                        // The root keeps its full name; on a narrow screen the levels between give way before the current one.
                        const className = cn(PARENT, index === 0 ? 'shrink-0' : 'min-w-[4ch] shrink-[1000] truncate');
                        return (
                            <Fragment key={parent.label}>
                                {'href' in parent ? (
                                    <Link prefetch href={parent.href} title={parent.label} className={className}>
                                        {parent.label}
                                    </Link>
                                ) : (
                                    <button type="button" onClick={parent.onBack} className={className}>
                                        {parent.label}
                                    </button>
                                )}
                                <span aria-hidden className="shrink-0 text-muted-foreground/60">
                                    /
                                </span>
                            </Fragment>
                        );
                    })}
                    <h2 aria-current="page" title={name} className="min-w-0 truncate font-semibold text-foreground">
                        {name}
                    </h2>
                    {copy && (
                        <Button
                            type="button"
                            variant="ghost"
                            size="icon-sm"
                            className="shrink-0 text-muted-foreground"
                            aria-label={`Copy ${copy}`}
                            title="Copy"
                            onClick={() =>
                                void copyText(copy).then((ok) =>
                                    ok ? setCopied(true) : toast.error('Could not copy.'),
                                )
                            }
                        >
                            {copied ? <Check /> : <Copy />}
                        </Button>
                    )}
                </nav>
                <p className="text-xs text-muted-foreground">{detail}</p>
            </div>
            {action && <div className="flex shrink-0 items-center gap-2">{action}</div>}
        </div>
    );
}
