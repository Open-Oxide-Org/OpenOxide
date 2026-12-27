import { Link } from '@inertiajs/react';
import { ArrowRight } from 'lucide-react';
import { revealScrollbar } from '../../../lib/revealScrollbar';
import { cn } from '../../../lib/utils';
import type { LiveContainer } from '../../shared/liveContainers';
import { ServiceIcon } from '../../shared/ServiceIcon';
import { formatContainerMemory, formatCpu } from '../../shared/serviceStats';
import { type ServerApplication, STATE_DOT } from '../ServerSections';
import { iconSource } from './ContainersSection';
import type { OverviewSectionProps } from './OverviewSection';

export type OverviewContainersCardProps = Pick<
    OverviewSectionProps,
    'applications' | 'containers' | 'runningContainers' | 'onSelectSection'
> & { offline: boolean };

/** `stack_app.1.<task id>`, or `stack_agent.<node id>.<task id>` for a global service. */
const SWARM_TASK = /\.(\d+|[a-z0-9]{25})\.[a-z0-9]{25}$/;
/** `project-service-1` */
const COMPOSE_REPLICA = /^(.+)-(\d+)$/;

const FOCUS = 'outline-none focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset';
const GRID = 'flex w-full min-w-0 items-center gap-3 px-4 @max-[22rem]:gap-2';
const MEMORY_COLUMN = 'flex w-28 shrink-0 items-center justify-end gap-2 @max-[24rem]:w-14';
const CPU_COLUMN = 'w-11 shrink-0 text-right @max-[16rem]:hidden';

interface Row {
    container: LiveContainer;
    app?: ServerApplication;
    name: string;
    part: string | null;
    replica: string | null;
}

function describe(container: LiveContainer, app?: ServerApplication): Row {
    const task = SWARM_TASK.exec(container.name);
    const base = task ? container.name.slice(0, task.index) : container.name;
    // Only a compose service name before the number proves it is a replica index, not part of the name.
    const replica = container.service && !task ? COMPOSE_REPLICA.exec(base) : null;
    const isReplica = replica?.[1].endsWith(`-${container.service}`);
    const slot = task ? (/^\d+$/.test(task[1]) ? task[1] : null) : isReplica ? replica![2] : null;
    const name = app?.name ?? (isReplica ? replica![1] : base);
    const part = app?.kind === 'compose' && container.service !== name ? container.service : null;
    return { container, app, name, part, replica: slot };
}

const rank = ({ state, health }: LiveContainer) => (health === 'unhealthy' ? 0 : state === 'running' ? 1 : 2);

function ContainerRow({
    row: { container, app, name, part, replica },
    numbered,
    offline,
    largest,
}: {
    row: Row;
    numbered: boolean;
    offline: boolean;
    largest: number;
}) {
    const running = !offline && container.state === 'running';
    const unhealthy = !offline && container.health === 'unhealthy';
    const starting = running && container.health === 'starting';
    const status = offline ? 'unknown' : unhealthy ? 'unhealthy' : starting ? 'health starting' : container.state;
    const dot = offline ? 'idle' : unhealthy ? 'failed' : starting ? 'restarting' : container.state;
    const memory = running ? container.mem_used : null;
    const cpu = running ? container.cpu_percent : null;
    const tag = [part, numbered && replica && `#${replica}`].filter(Boolean).join(' ');

    const content = (
        <>
            <span
                aria-hidden="true"
                className={cn('size-1.5 shrink-0 rounded-full', STATE_DOT[dot] ?? 'bg-muted-foreground/40')}
            />
            <ServiceIcon service={iconSource(container, app)} className="size-4 shrink-0" />
            <span className="flex min-w-0 flex-1 items-baseline gap-1.5">
                <span
                    className={cn(
                        'truncate text-[13px] font-medium',
                        running ? 'text-foreground' : 'text-muted-foreground',
                    )}
                >
                    {name}
                </span>
                {tag && <span className="min-w-0 shrink-[2] truncate text-[11px] text-muted-foreground">{tag}</span>}
                {unhealthy ? (
                    <span className="shrink-0 text-[11px] text-danger">Unhealthy</span>
                ) : (
                    <span className="sr-only">{status}</span>
                )}
            </span>
            <span className={cn(MEMORY_COLUMN, 'text-xs text-foreground tabular-nums')}>
                {/* Memory relative to the largest container here. */}
                <span
                    aria-hidden="true"
                    className="flex h-1 w-10 shrink-0 overflow-hidden rounded-full bg-muted @max-[24rem]:hidden"
                >
                    <span
                        className="rounded-full bg-current text-metric-memory transition-[width] duration-700 motion-reduce:transition-none"
                        style={{ width: `${((memory ?? 0) / largest) * 100}%` }}
                    />
                </span>
                <span className="w-14 shrink-0 text-right whitespace-nowrap">
                    {memory === null ? (
                        <span className="text-muted-foreground/60">—</span>
                    ) : (
                        formatContainerMemory(memory, 0)
                    )}
                </span>
            </span>
            <span className={cn(CPU_COLUMN, 'text-xs text-muted-foreground tabular-nums')}>
                {cpu === null ? <span className="text-muted-foreground/60">—</span> : formatCpu(cpu)}
            </span>
        </>
    );
    const title = `${container.name} · ${status}`;
    const className = cn(GRID, 'h-10');

    return (
        <li className={cn(unhealthy && 'bg-danger-bg')}>
            {app ? (
                <Link
                    href={`/services/${app.id}`}
                    title={title}
                    className={cn(className, 'transition-colors hover:bg-muted/40', FOCUS)}
                >
                    {content}
                </Link>
            ) : (
                <div title={title} className={className}>
                    {content}
                </div>
            )}
        </li>
    );
}

function Empty({ children }: { children: string }) {
    return (
        <p className="flex flex-1 items-center justify-center px-4 py-10 text-xs text-muted-foreground">{children}</p>
    );
}

export function OverviewContainersCard({
    applications,
    containers,
    runningContainers,
    offline,
    onSelectSection,
}: OverviewContainersCardProps) {
    const apps = new Map(applications.map((app) => [app.id, app]));
    const rows = [...(containers ?? [])]
        .sort((a, b) => rank(a) - rank(b) || (b.mem_used ?? 0) - (a.mem_used ?? 0) || a.name.localeCompare(b.name))
        .map((container) => describe(container, apps.get(container.service_id)));
    const label = (row: Row) => `${row.name}\n${row.part ?? ''}`;
    const seen = new Map<string, number>();
    for (const row of rows) seen.set(label(row), (seen.get(label(row)) ?? 0) + 1);

    const largest = Math.max(1, ...rows.map(({ container }) => container.mem_used ?? 0));
    const unhealthy = offline ? 0 : rows.filter(({ container }) => container.health === 'unhealthy').length;
    const note = offline
        ? 'Server offline'
        : containers &&
          `${runningContainers ?? 0} of ${containers.length} running${unhealthy > 0 ? ` · ${unhealthy} unhealthy` : ''}`;

    return (
        <section aria-label="Containers" className="flex min-w-0 flex-col gap-2 xl:min-h-0">
            <h2 className="flex h-6 shrink-0 items-baseline gap-2 text-[13px] font-medium text-foreground">
                Containers
                {note && (
                    <span className="truncate text-xs font-normal text-muted-foreground tabular-nums">{note}</span>
                )}
            </h2>

            <div className="@container flex min-h-0 flex-1 flex-col overflow-hidden rounded-xl border border-border/70 bg-card">
                {rows.length === 0 ? (
                    <Empty>
                        {offline
                            ? 'Containers are unavailable while offline'
                            : containers === null
                              ? 'Reading containers…'
                              : 'No containers on this server'}
                    </Empty>
                ) : (
                    <>
                        <div
                            aria-hidden="true"
                            className={cn(
                                GRID,
                                'h-9 shrink-0 border-b border-border/70 text-[11px] text-muted-foreground',
                            )}
                        >
                            <span className="min-w-0 flex-1">Container</span>
                            <span className={MEMORY_COLUMN}>Memory</span>
                            <span className={CPU_COLUMN}>CPU</span>
                        </div>
                        {/* Out of flow, so the row count never sizes the page. */}
                        <div className="relative min-h-64 flex-1 xl:min-h-0">
                            <ul
                                className="scrollbar-while-scrolling absolute inset-0 divide-y divide-border/70 overflow-y-auto overscroll-contain"
                                onScroll={revealScrollbar}
                            >
                                {rows.map((row) => (
                                    <ContainerRow
                                        key={row.container.name}
                                        row={row}
                                        numbered={(seen.get(label(row)) ?? 0) > 1}
                                        offline={offline}
                                        largest={largest}
                                    />
                                ))}
                            </ul>
                        </div>
                    </>
                )}
                <button
                    type="button"
                    onClick={() => onSelectSection('docker/containers')}
                    className={cn(
                        'group mt-auto flex h-10 w-full shrink-0 cursor-pointer items-center justify-center gap-1.5 border-t border-border/70 text-xs text-muted-foreground tabular-nums shadow-none! transition-colors hover:bg-muted/40 hover:text-foreground',
                        FOCUS,
                    )}
                >
                    {rows.length > 0 ? `View all (${rows.length})` : 'View all'}
                    <ArrowRight
                        aria-hidden="true"
                        className="size-3 transition-transform group-hover:translate-x-0.5 motion-reduce:transition-none"
                    />
                </button>
            </div>
        </section>
    );
}
