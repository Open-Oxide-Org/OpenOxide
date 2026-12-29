import { Check, Download, Loader2, RotateCw, X } from 'lucide-react';
import { type ReactNode, useEffect, useRef } from 'react';
import { revealScrollbar } from '../../../lib/revealScrollbar';
import { cn } from '../../../lib/utils';
import { Button } from '../../ui/button';
import { familyOf, PackageIcon } from './packageFamily';
import type { InstallState } from './packageInstall';
import type { PackageCandidate } from './packageSearch';

export const cardId = (index: number) => `package-card-${index}`;

interface CardActions {
    /** One change runs on a server at a time, so the other cards wait. */
    busy: boolean;
    onPick: (name: string) => void;
    onInstall: (name: string) => void;
    onDismiss: (name: string) => void;
}

export function PackageCards({
    id,
    label,
    packages,
    stateOf,
    selected,
    highlighted,
    ...actions
}: CardActions & {
    id: string;
    label: string;
    packages: PackageCandidate[];
    stateOf: (name: string) => InstallState;
    selected: string;
    highlighted: number;
}) {
    const list = useRef<HTMLDivElement>(null);
    // Changes when a card starts or fails, which is when it must be in view.
    const changed = packages
        .filter(({ name }) => ['installing', 'failed'].includes(stateOf(name).kind))
        .map(({ name }) => `${name}:${stateOf(name).kind}`)
        .join();
    const seen = useRef('');

    useEffect(() => {
        list.current?.querySelector('[data-highlighted]')?.scrollIntoView({ block: 'nearest' });
    }, [highlighted]);

    useEffect(() => {
        const before = seen.current.split(',');
        seen.current = changed;
        const fresh = changed.split(',').find((entry) => entry && !before.includes(entry));
        if (!fresh) return;
        const index = packages.findIndex(({ name }) => fresh === `${name}:${stateOf(name).kind}`);
        list.current?.querySelector(`#${cardId(index)}`)?.scrollIntoView({ block: 'nearest' });
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [changed]);

    return (
        <div className="@container flex min-h-0 flex-1 flex-col">
            {/* The top fades out over its own padding, so cards never end on a hard cut. */}
            <div
                onScroll={revealScrollbar}
                className="scrollbar-while-scrolling min-h-0 flex-1 scroll-pt-3 scroll-pb-6 overflow-x-hidden overflow-y-auto overscroll-contain pt-3 pb-6 pl-6 [mask-image:linear-gradient(to_bottom,transparent,black_0.75rem)] motion-safe:scroll-smooth"
            >
                {/* Sized from the sheet rather than the scroll box, so the scrollbar sits in the margin. */}
                <div
                    ref={list}
                    id={id}
                    role="grid"
                    aria-label={label}
                    className="grid w-[calc(100cqw-3rem)] grid-flow-row-dense auto-rows-max grid-cols-1 gap-3 @lg:grid-cols-2"
                >
                    {packages.map((entry, index) => (
                        <PackageCard
                            key={entry.name}
                            id={cardId(index)}
                            entry={entry}
                            state={stateOf(entry.name)}
                            selected={entry.name === selected}
                            highlighted={index === highlighted}
                            {...actions}
                        />
                    ))}
                </div>
            </div>
        </div>
    );
}

function PackageCard({
    id,
    entry,
    state,
    selected,
    highlighted,
    busy,
    onPick,
    onInstall,
    onDismiss,
}: CardActions & {
    id: string;
    entry: PackageCandidate;
    state: InstallState;
    selected: boolean;
    highlighted: boolean;
}) {
    const { name } = entry;
    const failure = state.kind === 'failed' ? state.failure : null;

    return (
        <div
            id={id}
            role="row"
            aria-selected={selected}
            aria-busy={state.kind === 'installing' || undefined}
            data-state={state.kind}
            data-highlighted={highlighted || undefined}
            // Keeps the focus in the input, so the keyboard carries on from a click.
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => onPick(name)}
            className={cn(
                'flex min-w-0 cursor-pointer flex-col gap-2.5 rounded-lg border border-border bg-card p-3.5 transition-[border-color,background-color,box-shadow] duration-200 hover:border-foreground/25',
                state.kind === 'installing' && 'border-success-border hover:border-success-border',
                failure && 'border-destructive/35 hover:border-destructive/50',
                highlighted && 'border-foreground/40 bg-accent',
                selected && 'ring-1 ring-foreground/35 ring-inset',
            )}
        >
            <div role="gridcell" className="flex min-w-0 items-center gap-3">
                <span className="flex size-8 shrink-0 items-center justify-center rounded-md bg-muted">
                    <PackageIcon family={familyOf(name)} className="size-4.5" />
                </span>
                <span className="min-w-0 flex-1 truncate font-mono text-[13px] font-medium" title={name}>
                    {name}
                </span>
                <span className="flex h-7 shrink-0 items-center gap-1">
                    {state.kind === 'installed' ? (
                        <Status className="text-success">
                            <Check aria-hidden className="size-3.5" strokeWidth={2.5} />
                            Installed
                        </Status>
                    ) : state.kind === 'installing' ? (
                        <Status className="text-muted-foreground">
                            <Loader2 aria-hidden className="size-3.5 animate-spin text-success" />
                            Installing…
                        </Status>
                    ) : (
                        <>
                            {failure && (
                                <Status className="mr-2 text-destructive">
                                    <span aria-hidden className="size-1.5 rounded-full bg-destructive" />
                                    Failed
                                </Status>
                            )}
                            <CardButton
                                label={`${failure ? 'Retry' : 'Install'} ${name}`}
                                disabled={busy}
                                onClick={() => onInstall(name)}
                            >
                                {failure ? <RotateCw /> : <Download />}
                                {failure ? 'Retry' : 'Install'}
                            </CardButton>
                            {failure && (
                                <CardButton iconOnly label={`Dismiss ${name}`} onClick={() => onDismiss(name)}>
                                    <X />
                                </CardButton>
                            )}
                        </>
                    )}
                </span>
            </div>
            {failure ? (
                <p
                    role="gridcell"
                    title={failure.reason}
                    className="line-clamp-2 text-xs/5 break-words text-destructive"
                >
                    {failure.reason}
                </p>
            ) : (
                entry.summary && (
                    <p role="gridcell" title={entry.summary} className="line-clamp-2 text-xs/5 text-muted-foreground">
                        {entry.summary}
                    </p>
                )
            )}
        </div>
    );
}

function Status({ className, children }: { className?: string; children: ReactNode }) {
    return (
        <span role="status" className={cn('flex items-center gap-1.5 text-xs font-medium', className)}>
            {children}
        </span>
    );
}

function CardButton({
    label,
    iconOnly = false,
    disabled,
    onClick,
    children,
}: {
    label: string;
    iconOnly?: boolean;
    disabled?: boolean;
    onClick: () => void;
    children: ReactNode;
}) {
    return (
        <Button
            type="button"
            variant={iconOnly ? 'ghost' : 'outline'}
            size={iconOnly ? 'icon-sm' : 'sm'}
            aria-label={label}
            title={iconOnly ? label : undefined}
            disabled={disabled}
            onClick={(event) => {
                event.stopPropagation();
                onClick();
            }}
            className={cn('[&_svg]:size-3.5', iconOnly ? 'text-muted-foreground' : 'h-7 px-2.5')}
        >
            {children}
        </Button>
    );
}
