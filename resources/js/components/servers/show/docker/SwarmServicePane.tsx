import { Layers, Loader2, RefreshCw, ScrollText, ServerOff } from 'lucide-react';
import { useState } from 'react';
import { createPortal } from 'react-dom';
import { cn } from '../../../../lib/utils';
import { DrillTitle } from '../../../DrillTitle';
import { LogViewer } from '../../../services/LogViewer';
import { ServiceIcon } from '../../../shared/ServiceIcon';
import { Button } from '../../../ui/button';
import { DotLabel, type DotTone } from '../../../ui/dot-label';
import {
    CellIcon,
    CellTitle,
    DataTable,
    PaginationFooter,
    RowAction,
    RowActions,
    TableEmpty,
    Td,
    Th,
    Tr,
    usePagination,
} from '../../../ui/table';
import { useInspection } from '../../ServerSections';
import { DockerSheet, DockerSheetHeader, Reading, Unreadable } from './InspectSheet';
import type { ContainerLogs, DockerList, SwarmServiceRow, SwarmServiceTask } from './types';

const LOG_LINES = 500;

/** One service's tasks in the place of the services list; a task's logs open beside them. */
export function SwarmServicePane({
    serverId,
    id,
    service,
    titleSlot,
    onBack,
}: {
    serverId: number;
    id: string;
    /** Undefined until the list has been read. */
    service: SwarmServiceRow | undefined;
    /** Where the page's title goes while drilled. */
    titleSlot: HTMLElement | null;
    onBack: () => void;
}) {
    const url = `/servers/${serverId}/docker/swarm/services/${encodeURIComponent(id)}`;
    const tasks = useInspection<DockerList<SwarmServiceTask>>(`${url}/tasks`, true);
    const [opened, setOpened] = useState<SwarmServiceTask | null>(null);
    // The last task stays so the content survives the slide-out.
    const [shown, setShown] = useState(opened);
    if (opened && opened !== shown) setShown(opened);
    const name = service?.name ?? id;

    return (
        <div className="flex min-h-0 flex-1 flex-col">
            {titleSlot &&
                createPortal(
                    <DrillTitle
                        parents={[{ label: 'Swarm', onBack }]}
                        name={name}
                        copy={name}
                        detail={<span className="block truncate">{service?.image.split('@')[0]}</span>}
                        action={
                            <Button
                                type="button"
                                variant="outline"
                                size="icon"
                                aria-label="Refresh tasks"
                                title="Refresh tasks"
                                disabled={tasks.loading}
                                onClick={tasks.reload}
                            >
                                <RefreshCw className={cn('size-4', tasks.loading && 'animate-spin')} />
                            </Button>
                        }
                    />,
                    titleSlot,
                )}
            <Tasks {...tasks} onTask={setOpened} />
            <DockerSheet open={opened !== null} onClose={() => setOpened(null)}>
                {shown && (
                    <>
                        <DockerSheetHeader title={shown.name} subtitle={`${shown.id.slice(0, 12)} · ${shown.node}`}>
                            <DotLabel tone={taskTone(shown)} title={shown.error ?? undefined} className="text-xs">
                                {shown.current_state}
                            </DotLabel>
                        </DockerSheetHeader>
                        <Logs
                            key={shown.id}
                            url={`${url}/logs?tail=${LOG_LINES}&task=${encodeURIComponent(shown.id)}`}
                        />
                    </>
                )}
            </DockerSheet>
        </div>
    );
}

const TASK_TONES: Record<string, DotTone> = {
    running: 'success',
    complete: 'success',
    failed: 'danger',
    rejected: 'danger',
    orphaned: 'danger',
    shutdown: 'muted',
    remove: 'muted',
};

function taskTone(task: SwarmServiceTask): DotTone {
    const state = task.current_state.trim().split(/\s+/)[0].toLowerCase();
    if (task.error && state !== 'running') return 'danger';
    return TASK_TONES[state] ?? 'warning';
}

function Tasks({
    result,
    reload,
    onTask,
}: ReturnType<typeof useInspection<DockerList<SwarmServiceTask>>> & { onTask: (task: SwarmServiceTask) => void }) {
    const tasks = result?.state === 'ready' ? result.report.items : [];
    const pagination = usePagination(tasks, 'server-docker-swarm-tasks');

    if (result === null) {
        return (
            <TableEmpty
                className="appear-late flex-1"
                icon={<Loader2 className="size-8 animate-spin" strokeWidth={1.5} />}
                title="Asking the server…"
            />
        );
    }
    if (result.state === 'unavailable') {
        return <Failed title="Tasks could not be read" reason={result.reason} onRetry={reload} />;
    }
    if (tasks.length === 0) {
        return (
            <TableEmpty
                className="flex-1"
                icon={<Layers className="size-8" strokeWidth={1.5} />}
                title="No task is scheduled"
            />
        );
    }

    return (
        <DataTable
            storageKey="server-docker-swarm-task-columns"
            minWidth={1000}
            className="min-h-64"
            head={
                <>
                    <Th first width={300}>
                        Task
                    </Th>
                    <Th width={120}>Node</Th>
                    <Th width={200}>State</Th>
                    <Th width={100}>Desired</Th>
                    <Th width={160}>Image</Th>
                    <Th width={110}>Ports</Th>
                    <Th>Error</Th>
                    <Th width={90} align="right">
                        Actions
                    </Th>
                </>
            }
            footer={<PaginationFooter pagination={pagination} noun="task" />}
        >
            {pagination.paged.map((task) => (
                <Tr key={task.id} onClick={() => onTask(task)}>
                    <Td first mono>
                        <CellTitle
                            icon={
                                <CellIcon>
                                    <ServiceIcon
                                        service={{ kind: 'compose', image: task.image }}
                                        className="size-4.5"
                                        bundledOnly
                                    />
                                </CellIcon>
                            }
                            title={<span title={task.name}>{task.name}</span>}
                        />
                    </Td>
                    <Td mono>
                        <span className="truncate" title={task.node}>
                            {task.node || '—'}
                        </span>
                    </Td>
                    <Td>
                        <DotLabel tone={taskTone(task)} title={task.current_state}>
                            {task.current_state}
                        </DotLabel>
                    </Td>
                    <Td muted>{task.desired_state}</Td>
                    <Td mono muted>
                        <span className="truncate" title={task.image}>
                            {task.image}
                        </span>
                    </Td>
                    <Td mono muted>
                        <span className="truncate" title={task.ports}>
                            {task.ports || '—'}
                        </span>
                    </Td>
                    <Td muted>
                        {task.error ? (
                            <span className="truncate text-destructive" title={task.error}>
                                {task.error}
                            </span>
                        ) : (
                            '—'
                        )}
                    </Td>
                    <Td align="right">
                        <RowActions>
                            <RowAction label={`Logs of ${task.name}`} onClick={() => onTask(task)}>
                                <ScrollText className="size-3.5" />
                            </RowAction>
                        </RowActions>
                    </Td>
                </Tr>
            ))}
        </DataTable>
    );
}

function Logs({ url }: { url: string }) {
    const { result, loading, reload } = useInspection<ContainerLogs>(url, true);

    if (result === null) return <Reading />;
    if (result.state === 'unavailable') {
        return <Unreadable title="Logs could not be read" reason={result.reason} onRetry={reload} />;
    }

    return (
        <LogViewer
            logs={result.report.logs}
            emptyText="This task has not written anything."
            className="min-h-0 flex-1"
            actions={
                <Button
                    type="button"
                    variant="ghost"
                    size="icon-sm"
                    aria-label="Refresh logs"
                    title="Refresh logs"
                    disabled={loading}
                    onClick={reload}
                >
                    <RefreshCw className={cn(loading && 'animate-spin')} />
                </Button>
            }
        />
    );
}

function Failed({ title, reason, onRetry }: { title: string; reason: string; onRetry: () => void }) {
    return (
        <TableEmpty
            className="flex-1"
            icon={<ServerOff className="size-8" strokeWidth={1.5} />}
            title={title}
            hint={reason}
            action={
                <Button type="button" size="sm" variant="outline" onClick={onRetry}>
                    <RefreshCw /> Try again
                </Button>
            }
        />
    );
}
