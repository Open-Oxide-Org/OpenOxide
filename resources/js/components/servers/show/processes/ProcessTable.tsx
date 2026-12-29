import {
    CircleStop,
    Cog,
    Container,
    Cpu,
    Layers,
    Lock,
    type LucideIcon,
    MemoryStick,
    SearchX,
    Shield,
    Skull,
    SquareTerminal,
} from 'lucide-react';
import { useEffect } from 'react';
import { cn } from '../../../../lib/utils';
import { Button } from '../../../ui/button';
import { DotLabel } from '../../../ui/dot-label';
import { DataTable, PaginationFooter, TableEmpty, TableFooter, Td, Th, Tr, usePagination } from '../../../ui/table';
import { BulkAction, BulkBar, useSelection } from '../docker/bulk';
import { formatSize } from '../MetricCharts';
import {
    canSignal,
    type Heat,
    formatElapsed,
    meter,
    type ProcessEntry,
    processKey,
    type ProcessScope,
    type ProcessSort,
    PROTECTION_REASONS,
    type Signal,
    shortCommand,
} from './processes';
import { ProcessMenu } from './ProcessMenu';
import { STATES } from './states';

const ROW = 36;

const SCOPES: Record<ProcessScope, { label: string; icon: LucideIcon }> = {
    host: { label: 'Runs on the host', icon: SquareTerminal },
    docker: { label: 'Runs in a container', icon: Container },
    kernel: { label: 'Kernel thread', icon: Cog },
};

const HEAT: Record<Heat, { bar: string; text: string }> = {
    normal: { bar: 'bg-primary/70', text: '' },
    warm: { bar: 'bg-warning', text: 'text-warning' },
    hot: { bar: 'bg-danger', text: 'font-medium text-danger' },
};

// Narrow screens keep what ranks a process and what acts on it, without sideways scrolling; the row menu has the rest.
const column = {
    check: 'max-lg:w-[38px]! max-lg:px-2.5!',
    pid: 'max-lg:hidden',
    name: 'max-xl:w-auto! max-lg:pl-1! max-lg:pr-2!',
    command: 'max-xl:hidden',
    user: 'max-[1400px]:hidden',
    cpu: 'max-lg:w-[62px]! max-lg:px-2!',
    memory: 'max-lg:w-[72px]! max-lg:px-2!',
    state: 'max-xl:hidden',
    uptime: 'max-[1400px]:hidden',
    actions: 'max-lg:w-10! max-lg:px-1.5!',
};

interface Sorting {
    sort: ProcessSort;
    onSort: (sort: ProcessSort) => void;
}

function columns({ sort, onSort }: Sorting) {
    const sorting = (by: ProcessSort, direction: 'asc' | 'desc') => ({
        sorted: sort === by ? direction : undefined,
        onSort: () => onSort(by),
    });
    return (
        <>
            <Th width={78} className={column.pid} {...sorting('pid', 'asc')}>
                PID
            </Th>
            <Th width={178} className={column.name} {...sorting('name', 'asc')}>
                Process
            </Th>
            <Th className={column.command}>Command</Th>
            <Th width={88} className={column.user}>
                User
            </Th>
            <Th
                width={108}
                align="right"
                className={column.cpu}
                icon={<Cpu className="size-3.5 max-lg:hidden" />}
                {...sorting('cpu', 'desc')}
            >
                CPU
            </Th>
            <Th
                width={124}
                align="right"
                className={column.memory}
                icon={<MemoryStick className="size-3.5 max-lg:hidden" />}
                {...sorting('memory', 'desc')}
            >
                RAM
            </Th>
            <Th width={100} className={column.state}>
                State
            </Th>
            <Th width={100} className={column.uptime}>
                Uptime
            </Th>
            <Th width={60} minWidth={60} className={column.actions}>
                Actions
            </Th>
        </>
    );
}

export function ProcessTable({
    rows,
    memTotal,
    cpuPending,
    filtered,
    busy,
    onSignal,
    onClearFilters,
    ...sorting
}: Sorting & {
    rows: ProcessEntry[];
    /** What a process's memory is measured against. */
    memTotal: number;
    cpuPending: boolean;
    filtered: boolean;
    busy: boolean;
    /** `unselect` is given when they are the ticked rows. */
    onSignal: (signal: Signal, processes: ProcessEntry[], unselect?: () => void) => void;
    onClearFilters: () => void;
}) {
    const pagination = usePagination(rows, 'server-processes', 50);
    const { setPage } = pagination;
    // A new order starts at its top.
    useEffect(() => setPage(1), [sorting.sort, filtered, setPage]);
    const selection = useSelection(rows.filter(canSignal), pagination.paged.filter(canSignal), processKey, {
        width: 54,
        height: ROW,
        className: column.check,
    });

    if (rows.length === 0) {
        return (
            <TableEmpty
                className="flex-1"
                icon={
                    filtered ? (
                        <SearchX className="size-8" strokeWidth={1.5} />
                    ) : (
                        <Layers className="size-8" strokeWidth={1.5} />
                    )
                }
                title={filtered ? 'No processes match' : 'No processes'}
                hint={filtered ? 'Nothing running fits this search and filter.' : undefined}
                action={
                    filtered && (
                        <Button type="button" variant="outline" size="sm" onClick={onClearFilters}>
                            Clear filters
                        </Button>
                    )
                }
            />
        );
    }

    const count = selection.picked.length;
    const signalPicked = (signal: Signal) => onSignal(signal, selection.picked, selection.clear);

    return (
        // A new key whenever columns move, because saved widths are by position.
        <DataTable
            storageKey="server-processes-v3"
            minWidth={0}
            footer={
                <div className="relative shrink-0">
                    <BulkBar floating count={count} running={busy} onClear={selection.clear}>
                        <BulkAction
                            label="Terminate"
                            icon={<CircleStop />}
                            eligible={count}
                            running={busy}
                            onClick={() => signalPicked('term')}
                        />
                        <BulkAction
                            label="Force kill"
                            icon={<Skull />}
                            eligible={count}
                            running={busy}
                            danger
                            onClick={() => signalPicked('kill')}
                        />
                    </BulkBar>
                    <PaginationFooter pagination={pagination} noun="process" plural="processes" />
                </div>
            }
            head={
                <>
                    {selection.head}
                    {columns(sorting)}
                </>
            }
        >
            {pagination.paged.map((process) => (
                <Tr key={processKey(process)} selected={canSignal(process) && selection.has(process)}>
                    {canSignal(process) ? (
                        selection.cell(process, `${process.name} (${process.pid})`)
                    ) : (
                        <Td first height={ROW} className={column.check} />
                    )}
                    <Cells process={process} memTotal={memTotal} cpuPending={cpuPending} />
                    <Td height={ROW} className={cn('py-0!', column.actions)}>
                        <ProcessMenu process={process} busy={busy} onSignal={(signal) => onSignal(signal, [process])} />
                    </Td>
                </Tr>
            ))}
            {/* Lets the last rows scroll clear of the floating bar. */}
            {count > 0 && (
                <tr aria-hidden>
                    <td colSpan={10} className="h-16" />
                </tr>
            )}
        </DataTable>
    );
}

function Cells({ process, memTotal, cpuPending }: { process: ProcessEntry; memTotal: number; cpuPending: boolean }) {
    const { label, tone } = STATES[process.state];
    const { label: scope, icon: ScopeIcon } = SCOPES[process.scope];

    return (
        <>
            <Td mono muted height={ROW} className={column.pid}>
                {process.pid}
            </Td>
            <Td height={ROW} className={column.name}>
                <span role="img" aria-label={scope} title={scope} className="shrink-0 text-muted-foreground/70">
                    <ScopeIcon className="size-3.5" />
                </span>
                <span
                    title={process.name}
                    className={cn(
                        'truncate',
                        process.scope === 'kernel' ? 'text-muted-foreground' : 'font-medium text-foreground',
                    )}
                >
                    {process.name}
                </span>
                {process.scope !== 'kernel' && <ProtectionMark process={process} />}
            </Td>
            <Td mono muted height={ROW} className={column.command}>
                <span className="truncate" title={process.command}>
                    {shortCommand(process.command)}
                </span>
            </Td>
            <Td muted height={ROW} className={column.user}>
                <span className="truncate" title={process.user}>
                    {process.user}
                </span>
            </Td>
            <Td align="right" height={ROW} className={column.cpu}>
                <Reading
                    text={cpuPending ? '—' : `${process.cpu_percent.toFixed(1)}%`}
                    zero={process.cpu_percent < 0.05}
                    // Of one core, as the number is.
                    meter={meter(process.cpu_percent, 100, 50, 90)}
                />
            </Td>
            <Td align="right" height={ROW} className={column.memory}>
                <Reading
                    text={process.rss_bytes ? formatSize(process.rss_bytes) : '—'}
                    zero={process.rss_bytes === 0}
                    meter={meter(process.rss_bytes, memTotal, 25, 50)}
                />
            </Td>
            <Td muted height={ROW} className={column.state}>
                <DotLabel tone={tone}>{label}</DotLabel>
            </Td>
            <Td muted height={ROW} className={column.uptime}>
                {formatElapsed(process.uptime_seconds)}
            </Td>
        </>
    );
}

/** A number and its share of the limit. Nothing is drawn for idle rows, so the busy ones stand out. */
function Reading({ text, zero, meter: level }: { text: string; zero: boolean; meter: ReturnType<typeof meter> }) {
    return (
        <>
            {level && (
                <span
                    aria-hidden
                    className="mr-auto h-1 w-7 shrink-0 overflow-hidden rounded-full bg-foreground/[0.09] max-lg:hidden"
                >
                    <span
                        className={cn(
                            'block h-full min-w-0.5 rounded-full transition-[width] duration-500 ease-out motion-reduce:transition-none',
                            HEAT[level.heat].bar,
                        )}
                        style={{ width: `${level.share}%` }}
                    />
                </span>
            )}
            <span className={cn(zero ? 'text-muted-foreground/60' : level && HEAT[level.heat].text)}>{text}</span>
        </>
    );
}

function ProtectionMark({ process }: { process: ProcessEntry }) {
    if (!process.protection) return null;
    const reason = PROTECTION_REASONS[process.protection];
    const label = canSignal(process) ? `Critical: ${reason}` : `Cannot be signalled: ${reason}`;
    const Icon = canSignal(process) ? Shield : Lock;
    return (
        <span role="img" aria-label={label} title={label} className="shrink-0 text-warning/80">
            <Icon className="size-3" />
        </span>
    );
}

/** The table's own frame while the first reading is on its way, so nothing jumps when it lands. */
export function ProcessTableLoading(sorting: Sorting) {
    const bar = (width: string) => (
        <span className={cn('h-2 animate-pulse rounded-full bg-muted motion-reduce:animate-none', width)} />
    );
    return (
        <DataTable
            minWidth={0}
            className="appear-late"
            footer={<TableFooter>Reading processes…</TableFooter>}
            head={
                <>
                    <Th first width={54} minWidth={54} className={column.check} />
                    {columns(sorting)}
                </>
            }
        >
            {Array.from({ length: 14 }, (_, row) => (
                <Tr key={row}>
                    <Td first height={ROW} className={column.check} />
                    <Td height={ROW} className={column.pid}>
                        {bar('w-9')}
                    </Td>
                    <Td height={ROW} className={column.name}>
                        {bar(['w-20', 'w-28', 'w-16'][row % 3])}
                    </Td>
                    <Td height={ROW} className={column.command}>
                        {bar(['w-36', 'w-24', 'w-44', 'w-28'][row % 4])}
                    </Td>
                    <Td height={ROW} className={column.user}>
                        {bar('w-10')}
                    </Td>
                    <Td align="right" height={ROW} className={column.cpu}>
                        {bar('w-8')}
                    </Td>
                    <Td align="right" height={ROW} className={column.memory}>
                        {bar('w-11')}
                    </Td>
                    <Td height={ROW} className={column.state}>
                        {bar('w-14')}
                    </Td>
                    <Td height={ROW} className={column.uptime}>
                        {bar('w-10')}
                    </Td>
                    <Td height={ROW} className={column.actions} />
                </Tr>
            ))}
        </DataTable>
    );
}
