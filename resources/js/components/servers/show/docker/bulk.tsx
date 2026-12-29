import { Loader2, X } from 'lucide-react';
import { type ReactNode, useState } from 'react';
import { csrfToken } from '../../../../lib/csrfToken';
import { errorMessage } from '../../../../lib/errorMessage';
import { toast } from '../../../../lib/toast';
import { cn } from '../../../../lib/utils';
import { Button } from '../../../ui/button';
import { Checkbox } from '../../../ui/checkbox';
import { Td, Th } from '../../../ui/table';

/** Ticked rows of one list. Only rows the search and filters leave on show count as picked. */
export function useSelection<T>(
    rows: T[],
    page: T[],
    key: (row: T) => string,
    /** For a table denser than the default one. */
    { width = 56, height, className }: { width?: number; height?: number; className?: string } = {},
) {
    const [checked, setChecked] = useState<ReadonlySet<string>>(() => new Set());
    const picked = rows.filter((row) => checked.has(key(row)));
    const onPage = page.filter((row) => checked.has(key(row))).length;

    const set = (chosen: T[], on: boolean) =>
        setChecked((current) => {
            const next = new Set(current);
            for (const row of chosen) {
                if (on) next.add(key(row));
                else next.delete(key(row));
            }
            return next;
        });

    return {
        picked,
        has: (row: T) => checked.has(key(row)),
        clear: () => setChecked(new Set()),
        head: (
            <Th first width={width} minWidth={width} className={className}>
                <Checkbox
                    aria-label="Select all on this page"
                    checked={page.length > 0 && onPage === page.length}
                    indeterminate={onPage > 0 && onPage < page.length}
                    onCheckedChange={(on) => set(page, on)}
                />
            </Th>
        ),
        cell: (row: T, name: string) => (
            <Td first height={height} className={className}>
                {/* The row itself opens something on click. */}
                <span className="inline-flex" onClick={(event) => event.stopPropagation()}>
                    <Checkbox
                        aria-label={`Select ${name}`}
                        checked={checked.has(key(row))}
                        onCheckedChange={(on) => set([row], on)}
                    />
                </span>
            </Td>
        ),
    };
}

/** One request of a bulk run, such as `['delete', '/volumes/data']`, below `/servers/{server}/docker`. */
export type DockerRequest = [method: 'post' | 'delete', path: string, body?: object];

async function send(serverId: number, [method, path, body]: DockerRequest) {
    const response = await fetch(`/servers/${serverId}/docker${path}`, {
        method: method.toUpperCase(),
        headers: {
            Accept: 'application/json',
            'X-XSRF-TOKEN': csrfToken(),
            ...(body ? { 'Content-Type': 'application/json' } : {}),
        },
        body: body ? JSON.stringify(body) : undefined,
    });
    if (!response.ok) throw new Error(errorMessage(await response.text()) ?? 'The server refused.');
}

/** Sends the requests one after another and says how many worked, were left out and failed. */
export function useBulkRun(serverId: number, onSettled: () => void) {
    const [running, setRunning] = useState(false);

    const run = async (done: string, requests: DockerRequest[], skipped: number) => {
        setRunning(true);
        let worked = 0;
        const failures: string[] = [];
        for (const request of requests) {
            try {
                await send(serverId, request);
                worked += 1;
            } catch (failure) {
                failures.push((failure as Error).message);
            }
        }
        setRunning(false);
        const summary = [
            `${worked} ${done}`,
            skipped > 0 && `${skipped} skipped`,
            failures.length > 0 && `${failures.length} failed: ${failures[0]}`,
        ]
            .filter(Boolean)
            .join(', ');
        if (failures.length > 0) toast.error(summary);
        else toast.success(summary);
        onSettled();
    };

    return { run, running };
}

export function BulkBar({
    count,
    running,
    onClear,
    floating = false,
    children,
}: {
    count: number;
    running: boolean;
    onClear: () => void;
    /** Hovers over the rows, above the footer it shares a positioned parent with, so nothing shifts. */
    floating?: boolean;
    /** The actions. */
    children: ReactNode;
}) {
    if (count === 0) return null;
    return (
        <div
            role="toolbar"
            aria-label="Bulk actions"
            className={cn(
                'flex shrink-0 items-center gap-2 text-xs',
                floating
                    ? 'absolute bottom-full left-1/2 z-20 mb-3 -translate-x-1/2 rounded-xl border border-border bg-popover py-1.5 pr-1.5 pl-3.5 whitespace-nowrap shadow-[0_12px_28px_-6px_rgb(0_0_0/0.3)]'
                    : 'flex-wrap border-t border-border/70 px-4 py-2',
            )}
        >
            <p
                aria-live="polite"
                className={cn(
                    'flex items-center gap-2 font-medium text-foreground tabular-nums',
                    floating ? 'mr-1.5' : 'mr-auto',
                )}
            >
                {running && <Loader2 aria-label="Working" className="size-3.5 animate-spin" />}
                {count} selected
            </p>
            {children}
            <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                aria-label="Clear selection"
                title="Clear selection"
                onClick={onClear}
            >
                <X />
            </Button>
        </div>
    );
}

export function BulkAction({
    label,
    icon,
    eligible,
    running,
    danger = false,
    onClick,
}: {
    label: string;
    icon: ReactNode;
    /** How many of the picked rows it applies to. */
    eligible: number;
    running: boolean;
    danger?: boolean;
    onClick: () => void;
}) {
    return (
        <Button
            type="button"
            variant={danger ? 'destructive' : 'outline'}
            size="sm"
            aria-label={label}
            title={eligible === 0 ? `${label}: none of the selected allows it` : `${label} ${eligible}`}
            disabled={running || eligible === 0}
            onClick={onClick}
        >
            {icon}
            <span className="max-sm:hidden">{label}</span>
        </Button>
    );
}
