import { Loader2, LogOut } from 'lucide-react';
import { useEffect, useState } from 'react';
import { useRetained } from '../../hooks/useRetained';
import { AddRow, FormGrid, RemoveButton } from '../services/swarm/fields';
import { Field } from '../shared/FormKit';
import { dotOption } from '../shared/OptionIcons';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { SearchSelect } from '../ui/search-select';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../ui/sheet';
import { PANEL_HOST_LOCK, nodeTitle, unknownReason } from './swarmShared';
import { labelChange, labelError, type NodeChange, type NodeWorkload, type SwarmNode } from './swarmTypes';
import { WorkloadMeters, taskCount } from './swarmWorkload';

interface LabelRow {
    key: string;
    value: string;
}

const AVAILABILITY_OPTIONS = [
    dotOption('active', 'Active', 'success'),
    dotOption('pause', 'Paused (no new apps)', 'warning'),
    dotOption('drain', 'Drain (move apps elsewhere)', 'info'),
];

const ROLE_OPTIONS = [dotOption('worker', 'Worker', 'muted'), dotOption('manager', 'Manager', 'info')];

function toRows(labels: Record<string, string>): LabelRow[] {
    return Object.entries(labels)
        .sort(([a], [b]) => a.localeCompare(b))
        .map(([key, value]) => ({ key, value }));
}

function ServiceList({ workload }: { workload: NodeWorkload }) {
    if (workload.running_tasks === 0) {
        return <p className="text-xs text-muted-foreground">No tasks are running on this node.</p>;
    }
    const named = workload.services.filter((service) => service.name !== null);
    const hidden = workload.running_tasks - named.reduce((sum, service) => sum + service.running_tasks, 0);
    const rows = [...named, ...(hidden > 0 ? [{ name: 'Other services', running_tasks: hidden }] : [])];
    return (
        <ul className="divide-y divide-border rounded-md border border-border text-xs">
            {rows.map((service) => (
                <li key={service.name} className="flex items-center justify-between gap-3 px-3 py-2">
                    <span className="truncate font-mono" title={service.name ?? undefined}>
                        {service.name}
                    </span>
                    <span className="shrink-0 text-muted-foreground tabular-nums">
                        {taskCount(service.running_tasks)}
                    </span>
                </li>
            ))}
        </ul>
    );
}

export function NodeSheet({
    node: current,
    server,
    workload,
    lastManager,
    hasWorkers,
    busy,
    onClose,
    onUpdate,
    onLeave,
    onSelfLeave,
    panelHost = false,
}: {
    node: SwarmNode | null;
    /** The registered OpenOxide server this node maps to. */
    server?: { id: number; name: string } | null;
    workload?: NodeWorkload;
    /** The node is the cluster's only manager, so it cannot be demoted. */
    lastManager: boolean;
    /** Workers still depend on this cluster's manager, so the last manager cannot leave. */
    hasWorkers: boolean;
    busy: boolean;
    onClose: () => void;
    onUpdate: (node: SwarmNode, change: NodeChange) => void;
    onLeave?: (server: { id: number; name: string }) => void;
    /** Set when the node's server can only leave on its own, without a manager. */
    onSelfLeave?: () => void;
    /** The node is the machine the panel runs on, so leaving and removing are locked. */
    panelHost?: boolean;
}) {
    const node = useRetained(current);
    const [rows, setRows] = useState<LabelRow[]>([]);
    const saved = JSON.stringify(node?.labels ?? {});
    // Unsaved choices; nothing reaches the cluster until Save.
    const [draftAvailability, setDraftAvailability] = useState<SwarmNode['availability']>();
    const [draftRole, setDraftRole] = useState<SwarmNode['role']>();
    const open = current !== null;

    useEffect(() => {
        setRows(toRows(JSON.parse(saved)));
    }, [open, node?.id, saved]);
    useEffect(() => setDraftAvailability(undefined), [open, node?.id, node?.availability]);
    useEffect(() => setDraftRole(undefined), [open, node?.id, node?.role]);

    const setRow = (index: number, patch: Partial<LabelRow>) =>
        setRows((all) => all.map((row, at) => (at === index ? { ...row, ...patch } : row)));

    const filled = rows.filter((row) => row.key.trim());
    const availability = draftAvailability ?? node?.availability;
    const role = draftRole ?? node?.role;
    const edits: NodeChange = node
        ? {
              ...(availability !== node.availability && { availability }),
              ...(role !== node.role && { role }),
              ...labelChange(node.labels, Object.fromEntries(filled.map((row) => [row.key.trim(), row.value.trim()]))),
          }
        : {};
    const change = Object.keys(edits).length > 0 ? edits : null;
    const errors = rows.map((row) => (row.key.trim() ? labelError(row.key.trim(), row.value.trim()) : null));

    const cannotDemote = node?.role === 'manager' && lastManager;
    const unreachable = node?.stale === 'unreachable';
    const unknown = node ? unknownReason(node) : null;
    const locked = busy || unreachable;

    return (
        <Sheet open={current !== null} onOpenChange={(open) => !open && onClose()}>
            <SheetContent side="right">
                <SheetHeader>
                    <SheetTitle className="pr-8">{node ? nodeTitle(node, server) : 'Node'}</SheetTitle>
                    <SheetDescription className="font-mono">
                        {[
                            server && node?.hostname && node.hostname !== server.name ? node.hostname : null,
                            node?.addr,
                            node?.engine_version && `Docker ${node.engine_version}`,
                        ]
                            .filter(Boolean)
                            .join(' · ') || 'Swarm node'}
                    </SheetDescription>
                </SheetHeader>

                {node && (
                    <>
                        <div className="flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto px-6 py-6">
                            {unknown && (
                                <p
                                    role="status"
                                    className="rounded-md border border-border bg-muted/40 px-3 py-2.5 text-xs text-muted-foreground"
                                >
                                    {unreachable
                                        ? `No manager of this cluster is reachable, so changes cannot be applied. Bring a manager back online. ${onSelfLeave ? 'This node can still leave the cluster on its own.' : 'An offline server can still be force-removed from its server page.'}`
                                        : `Status unknown (${unknown}). The values below are the last ones read.`}
                                </p>
                            )}
                            {workload && !node.stale && (
                                <Field label="Workload" hint="Reserved is what running services have set aside.">
                                    <div className="flex flex-col gap-3">
                                        <WorkloadMeters workload={workload} />
                                        <ServiceList workload={workload} />
                                    </div>
                                </Field>
                            )}
                            <FormGrid>
                                <Field label="Availability">
                                    <SearchSelect
                                        aria-label="Availability"
                                        value={availability ?? ''}
                                        options={AVAILABILITY_OPTIONS}
                                        disabled={locked}
                                        onValueChange={(value) =>
                                            setDraftAvailability(value as SwarmNode['availability'])
                                        }
                                    />
                                </Field>

                                <Field
                                    label="Role"
                                    hint={
                                        cannotDemote
                                            ? "This is the cluster's last manager. Promote another node first."
                                            : 'Managers also run the cluster.'
                                    }
                                >
                                    <SearchSelect
                                        aria-label="Role"
                                        value={role ?? ''}
                                        options={ROLE_OPTIONS}
                                        disabled={locked || cannotDemote}
                                        onValueChange={(value) => setDraftRole(value as SwarmNode['role'])}
                                    />
                                </Field>
                            </FormGrid>

                            <Field
                                label="Labels"
                                hint="Placement constraints match on these, like node.labels.edge==true."
                            >
                                <div className="flex flex-col gap-2">
                                    {rows.map((row, index) => (
                                        <div key={index} className="flex flex-col gap-1">
                                            <div className="flex items-center gap-1.5">
                                                <Input
                                                    aria-label={`Label key ${index + 1}`}
                                                    value={row.key}
                                                    placeholder="openoxide.edge"
                                                    className="font-mono"
                                                    onChange={(event) => setRow(index, { key: event.target.value })}
                                                />
                                                <Input
                                                    aria-label={`Label value ${index + 1}`}
                                                    value={row.value}
                                                    placeholder="true"
                                                    className="font-mono"
                                                    onChange={(event) => setRow(index, { value: event.target.value })}
                                                />
                                                <RemoveButton
                                                    label="Remove label"
                                                    onClick={() =>
                                                        setRows((all) => all.filter((_, at) => at !== index))
                                                    }
                                                />
                                            </div>
                                            {errors[index] && (
                                                <span className="text-[11px] leading-snug text-destructive">
                                                    {errors[index]}
                                                </span>
                                            )}
                                        </div>
                                    ))}
                                    <AddRow
                                        label="Add label"
                                        onAdd={() => setRows((all) => [...all, { key: '', value: '' }])}
                                    />
                                </div>
                            </Field>
                            {panelHost && (
                                <p
                                    id="panel-host-lock"
                                    className="rounded-md border border-border bg-muted/40 px-3 py-2.5 text-xs text-muted-foreground"
                                >
                                    {PANEL_HOST_LOCK}
                                </p>
                            )}
                        </div>

                        <SheetFooter className="sm:justify-between">
                            {panelHost ? (
                                <Button
                                    type="button"
                                    variant="outline"
                                    className="h-10 px-4 text-destructive"
                                    disabled
                                    aria-describedby="panel-host-lock"
                                >
                                    <LogOut className="size-3.5" />
                                    Remove from Swarm
                                </Button>
                            ) : onSelfLeave ? (
                                <Button
                                    type="button"
                                    variant="outline"
                                    className="h-10 px-4 text-destructive hover:text-destructive"
                                    disabled={busy}
                                    onClick={onSelfLeave}
                                >
                                    <LogOut className="size-3.5" />
                                    Leave cluster (force)
                                </Button>
                            ) : (
                                server &&
                                onLeave &&
                                !(cannotDemote && hasWorkers) && (
                                    <Button
                                        type="button"
                                        variant="outline"
                                        className="h-10 px-4 text-destructive hover:text-destructive"
                                        disabled={locked}
                                        onClick={() => onLeave(server)}
                                    >
                                        <LogOut className="size-3.5" />
                                        Remove from Swarm
                                    </Button>
                                )
                            )}
                            <Button
                                type="button"
                                className="h-10 px-5"
                                disabled={locked || !change || errors.some(Boolean)}
                                onClick={() => change && onUpdate(node, change)}
                            >
                                {busy && <Loader2 className="size-3.5 animate-spin" />}
                                Save changes
                            </Button>
                        </SheetFooter>
                    </>
                )}
            </SheetContent>
        </Sheet>
    );
}
