import { Link, router } from '@inertiajs/react';
import { ArrowRight, TriangleAlert } from 'lucide-react';
import type { ReactNode } from 'react';
import { cn } from '../../../lib/utils';
import type { AgentStatus } from '../../../types/agent';
import type { LiveContainer } from '../../shared/liveContainers';
import { ServiceIcon } from '../../shared/ServiceIcon';
import { formatContainerMemory, formatCpu } from '../../shared/serviceStats';
import { Td, Th, Tr, DataTable } from '../../ui/table';
import { type MetricSample } from '../ServerMonitoring';
import type { ServerApplication } from '../ServerSections';
import { DotLabel, type DotTone } from '../swarmShared';
import { type MonitoringRange } from './MonitoringSection';
import { OverviewContainersCard } from './OverviewContainersCard';
import { OverviewHostDetailsCard } from './OverviewHostDetailsCard';
import { OverviewVitals } from './OverviewVitals';

export interface OverviewServer {
    host: string;
    port: number;
    username: string;
    is_local: boolean | null;
    status: 'pending' | 'online' | 'offline';
    os_info: string | null;
    docker_version: string | null;
    agent_version: string | null;
    agent_status: AgentStatus;
    transport: 'auto' | 'agent' | 'ssh';
    public_ip: string | null;
    proxy_status: 'not_installed' | 'running' | 'stopped' | 'error';
    swarm_state: string | null;
    swarm_role: 'manager' | 'worker' | null;
    last_checked_at: string | null;
}

export type OverviewTarget = 'services' | 'containers' | 'monitoring' | 'firewall' | 'updates';

export interface OverviewSectionProps {
    server: OverviewServer;
    applications: ServerApplication[];
    containers: LiveContainer[] | null;
    runningContainers: number | null;
    samples: MetricSample[];
    range: MonitoringRange;
    cpu: number | null;
    memory: number | null;
    memUsed: number | null;
    memTotal: number | null;
    disk: number | null;
    diskUsed: number | null;
    diskTotal: number | null;
    onSelectSection: (section: OverviewTarget) => void;
}

/** What needs attention leads the list. */
const APP_STATUS: Record<ServerApplication['status'], { order: number; tone: DotTone; label: string }> = {
    failed: { order: 0, tone: 'danger', label: 'Failed' },
    building: { order: 1, tone: 'warning', label: 'Building' },
    running: { order: 2, tone: 'success', label: 'Running' },
    stopped: { order: 3, tone: 'muted', label: 'Stopped' },
    idle: { order: 4, tone: 'muted', label: 'Idle' },
};

/** Service rows the card keeps visible; a taller window fits more. */
const LISTED = 6;
/** Heights of the services table: the column head, a row's cell, the pinned footer and the card's edges. */
const HEAD_PX = 36;
const SERVICE_CELL_PX = 40;
const FOOTER_PX = 40;
const BORDER_PX = 2;

const FOCUS = 'outline-none focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset';
const SURFACE = 'flex min-h-0 flex-1 flex-col overflow-hidden rounded-xl border border-border/70 bg-card';

function Column({
    title,
    note,
    className,
    children,
}: {
    title: string;
    note?: string;
    className?: string;
    children: ReactNode;
}) {
    return (
        <section aria-label={title} className={cn('flex min-w-0 flex-col gap-2', className)}>
            <h2 className="flex h-6 shrink-0 items-baseline gap-2 text-[13px] font-medium text-foreground">
                {title}
                {note && (
                    <span className="truncate text-xs font-normal text-muted-foreground tabular-nums">{note}</span>
                )}
            </h2>
            {children}
        </section>
    );
}

function ViewAll({ count, onClick }: { count: number; onClick: () => void }) {
    return (
        <button
            type="button"
            onClick={onClick}
            className={cn(
                'group mt-auto flex h-10 w-full shrink-0 cursor-pointer items-center justify-center gap-1.5 border-t border-border/70 text-xs text-muted-foreground tabular-nums shadow-none! transition-colors hover:bg-muted/40 hover:text-foreground',
                FOCUS,
            )}
        >
            {count > 0 ? `View all (${count})` : 'View all'}
            <ArrowRight
                aria-hidden="true"
                className="size-3 transition-transform group-hover:translate-x-0.5 motion-reduce:transition-none"
            />
        </button>
    );
}

interface Usage {
    cpu: number | null;
    memory: number | null;
}

const add = (total: number | null, value: number | null) => (value === null ? total : (total ?? 0) + value);

/** A service's figures are the sum of its running containers. */
function usageByService(containers: LiveContainer[]): Map<number, Usage> {
    const usage = new Map<number, Usage>();
    for (const c of containers) {
        if (c.state !== 'running') continue;
        const total = usage.get(c.service_id) ?? { cpu: null, memory: null };
        usage.set(c.service_id, { cpu: add(total.cpu, c.cpu_percent), memory: add(total.memory, c.mem_used) });
    }
    return usage;
}

function ServiceRow({
    app,
    offline,
    usage,
    project,
    domains,
}: {
    app: ServerApplication;
    offline: boolean;
    usage?: Usage;
    project: string | null;
    domains: boolean;
}) {
    const href = `/services/${app.id}`;
    const state =
        offline && app.status === 'running' ? ({ tone: 'muted', label: 'Unknown' } as const) : APP_STATUS[app.status];
    const tint = app.status === 'failed' && 'bg-danger-bg';
    const cell = { height: SERVICE_CELL_PX, className: cn(tint) };

    return (
        <Tr onClick={() => router.visit(href)}>
            <Td first {...cell}>
                <ServiceIcon service={app} className="size-4 shrink-0" />
                {/* The row click is pointer only; this link serves the keyboard and new tabs. */}
                <Link
                    href={href}
                    onClick={(event) => event.stopPropagation()}
                    className={cn('truncate rounded-sm font-medium text-foreground', FOCUS)}
                >
                    {app.name}
                </Link>
                {project && (
                    <span className="hidden truncate text-[11px] text-muted-foreground 2xl:block">{project}</span>
                )}
            </Td>
            <Td {...cell}>
                <DotLabel tone={state.tone}>{state.label}</DotLabel>
            </Td>
            {domains && (
                <Td muted {...cell} className={cn('@max-[40rem]:hidden', tint)}>
                    {app.domain ?? <span className="text-muted-foreground/50">—</span>}
                </Td>
            )}
            <Td muted align="right" {...cell} className={cn('@max-[24rem]:hidden', tint)}>
                {offline || usage?.cpu == null ? '—' : formatCpu(usage.cpu)}
            </Td>
            <Td muted align="right" {...cell}>
                {offline || usage?.memory == null ? '—' : formatContainerMemory(usage.memory, 0)}
            </Td>
        </Tr>
    );
}

function Empty({ children }: { children: ReactNode }) {
    return (
        <p className="flex flex-1 items-center justify-center px-4 py-10 text-xs text-muted-foreground">{children}</p>
    );
}

export function OverviewSection({
    server,
    applications,
    containers,
    runningContainers,
    samples,
    range,
    cpu,
    memUsed,
    memTotal,
    disk,
    diskUsed,
    diskTotal,
    onSelectSection,
}: OverviewSectionProps) {
    const offline = server.status === 'offline';
    const failed = applications.filter((app) => app.status === 'failed').length;
    const running = offline ? 0 : applications.filter((app) => app.status === 'running').length;
    const listed = [...applications].sort(
        (a, b) => APP_STATUS[a.status].order - APP_STATUS[b.status].order || a.name.localeCompare(b.name),
    );
    // A project every app shares is named once in the header instead of on each row.
    const projects = new Set(applications.map((app) => app.project_name));
    const sharedProject = projects.size === 1 ? applications[0].project_name : null;
    const domains = applications.some((app) => app.domain);
    const appNote = [
        `${running} of ${applications.length} running`,
        failed > 0 && `${failed} failed`,
        sharedProject && `in ${sharedProject}`,
    ]
        .filter(Boolean)
        .join(' · ');
    const usage = usageByService(containers ?? []);
    return (
        <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-4 overflow-y-auto pb-1">
            {offline && (
                <p
                    role="status"
                    className="flex shrink-0 items-center gap-2.5 rounded-xl border border-danger-border bg-danger-bg px-4 py-2.5 text-xs text-danger"
                >
                    <TriangleAlert className="size-4 shrink-0" />
                    This server is offline. The figures below may be out of date.
                </p>
            )}

            <OverviewVitals
                samples={samples}
                range={range}
                offline={offline}
                cpu={cpu}
                memUsed={memUsed}
                memTotal={memTotal}
                disk={disk}
                diskUsed={diskUsed}
                diskTotal={diskTotal}
                onOpen={() => onSelectSection('monitoring')}
            />

            <div className="grid shrink-0 gap-4 lg:grid-cols-2 xl:grow xl:grid-cols-[minmax(0,1.45fr)_minmax(0,1.1fr)_minmax(0,15.5rem)] 2xl:grid-cols-[minmax(0,1.6fr)_minmax(0,1fr)_minmax(0,19rem)]">
                <Column
                    title="Services"
                    note={applications.length > 0 ? appNote : undefined}
                    className="lg:col-span-2 xl:col-span-1"
                >
                    {listed.length === 0 ? (
                        <div className={SURFACE}>
                            <Empty>Nothing deployed here yet</Empty>
                            <ViewAll count={0} onClick={() => onSelectSection('services')} />
                        </div>
                    ) : (
                        <div
                            className="@container relative flex-1"
                            style={{
                                minHeight:
                                    HEAD_PX +
                                    Math.min(listed.length, LISTED) * (SERVICE_CELL_PX + 1) +
                                    FOOTER_PX +
                                    BORDER_PX,
                            }}
                        >
                            <div className="absolute inset-0 flex flex-col">
                                <DataTable
                                    storageKey="server-overview-services"
                                    minWidth={0}
                                    className="bg-card"
                                    head={
                                        <>
                                            <Th first>Service</Th>
                                            <Th width={104}>Status</Th>
                                            {domains && <Th className="w-[30%] @max-[40rem]:hidden">Domain</Th>}
                                            <Th width={76} align="right" className="@max-[24rem]:hidden">
                                                CPU
                                            </Th>
                                            <Th width={104} align="right">
                                                Memory
                                            </Th>
                                        </>
                                    }
                                    footer={
                                        <ViewAll count={listed.length} onClick={() => onSelectSection('services')} />
                                    }
                                >
                                    {listed.map((app) => (
                                        <ServiceRow
                                            key={app.id}
                                            app={app}
                                            offline={offline}
                                            usage={usage.get(app.id)}
                                            project={sharedProject ? null : app.project_name}
                                            domains={domains}
                                        />
                                    ))}
                                </DataTable>
                            </div>
                        </div>
                    )}
                </Column>

                <OverviewContainersCard
                    applications={applications}
                    containers={containers}
                    runningContainers={runningContainers}
                    offline={offline}
                    onSelectSection={onSelectSection}
                />

                <OverviewHostDetailsCard server={server} onSelectSection={onSelectSection} />
            </div>
        </div>
    );
}
