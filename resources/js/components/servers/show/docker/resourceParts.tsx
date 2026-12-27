import { Link } from '@inertiajs/react';
import { Loader2, type LucideIcon, ServerOff } from 'lucide-react';
import type { ReactNode } from 'react';
import { allOption, dotOption } from '../../../shared/OptionIcons';
import { DotLabel } from '../../../ui/dot-label';
import { TableEmpty } from '../../../ui/table';
import type { Inspected } from '../../ServerSections';
import type { DockerItem, DockerList, DockerOwner } from './types';

export type UsageFilter = 'all' | 'used' | 'unused';

export const USAGE_FILTERS = [
    allOption<UsageFilter>('all', 'Any usage'),
    { ...dotOption('used', 'In use', 'success'), value: 'used' as const },
    { ...dotOption('unused', 'Unused', 'muted'), value: 'unused' as const },
];

export const matchesUsage = (item: DockerItem, filter: UsageFilter) =>
    filter === 'all' || (filter === 'used') === item.used_by.length > 0;

/** Why it cannot be removed, or null when it can. */
export function removalBlock(item: DockerItem): string | null {
    if (item.locked) return item.locked;
    return item.used_by.length > 0 ? `In use by ${item.used_by.join(', ')}` : null;
}

export const shortId = (id: string) => id.replace(/^sha256:/, '').slice(0, 12);

/** Docker names an anonymous volume with 64 hex digits, which say nothing to a reader. */
export const isHashName = (name: string) => /^[0-9a-f]{64}$/.test(name);
export const displayName = (name: string) => (isHashName(name) ? shortId(name) : name);

export function OwnerName({ owner }: { owner: DockerOwner }) {
    if (owner.kind === 'service') {
        return (
            <Link
                href={`/services/${owner.id}`}
                className="truncate hover:underline"
                onClick={(event) => event.stopPropagation()}
            >
                {owner.name}
            </Link>
        );
    }
    const label = owner.kind === 'system' ? 'OpenOxide' : owner.kind === 'orphan' ? 'Orphan' : 'External';
    return <span className="text-muted-foreground">{label}</span>;
}

export function UsedBy({ names }: { names: string[] }) {
    if (names.length === 0) return <DotLabel tone="muted">Unused</DotLabel>;
    return (
        <DotLabel tone="success" title={names.join('\n')}>
            {names.join(', ')}
        </DotLabel>
    );
}

/** The table's place while there is nothing to put in it; the toolbar above stays. */
export function ResourceList<T>({
    result,
    shown,
    noun,
    icon: Icon,
    emptyHint,
    children,
}: {
    result: Inspected<DockerList<T>> | null;
    /** Rows left after search and filters. */
    shown: number;
    /** Plural, such as `images`. */
    noun: string;
    icon: LucideIcon;
    emptyHint: string;
    children: ReactNode;
}) {
    if (result === null) {
        return (
            <TableEmpty
                className="appear-late flex-1"
                icon={<Loader2 className="size-8 animate-spin" strokeWidth={1.5} />}
                title="Asking the server…"
                hint="This can take a few seconds."
            />
        );
    }
    if (result.state === 'unavailable') {
        return (
            <TableEmpty
                className="flex-1"
                icon={<ServerOff className="size-8" strokeWidth={1.5} />}
                title={`Docker ${noun} could not be read`}
                hint={result.reason}
            />
        );
    }
    if (shown === 0) {
        const none = result.report.items.length === 0;
        return (
            <TableEmpty
                className="flex-1"
                icon={<Icon className="size-8" strokeWidth={1.5} />}
                title={none ? `No ${noun}` : `No ${noun} match`}
                hint={none ? emptyHint : 'Try a different search or filter.'}
            />
        );
    }
    return children;
}
