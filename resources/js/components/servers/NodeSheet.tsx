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
import { labelChange, labelError, type NodeChange, type SwarmNode } from './swarmTypes';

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

export function NodeSheet({
    node: current,
    server,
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

    useEffect(() => {
        setRows(toRows(JSON.parse(saved)));
    }, [node?.id, saved]);

    const setRow = (index: number, patch: Partial<LabelRow>) =>
        setRows((all) => all.map((row, at) => (at === index ? { ...row, ...patch } : row)));

    const filled = rows.filter((row) => row.key.trim());
    const change = node
        ? labelChange(node.labels, Object.fromEntries(filled.map((row) => [row.key.trim(), row.value.trim()])))
        : null;
    const errors = rows.map((row) => (row.key.trim() ? labelError(row.key.trim(), row.value.trim()) : null));

    const setAvailability = (value: string) => {
        if (!node || value === node.availability) return;
        onUpdate(node, { availability: value as NodeChange['availability'] });
    };

    const setRole = (value: string) => {
        if (!node || value === node.role) return;
        onUpdate(node, { role: value as NodeChange['role'] });
    };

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
                            <FormGrid>
                                <Field
                                    label="Availability"
                                    hint="Applies right away. You can undo it from the notification."
                                >
                                    <SearchSelect
                                        aria-label="Availability"
                                        value={node.availability}
                                        options={AVAILABILITY_OPTIONS}
                                        disabled={locked}
                                        onValueChange={setAvailability}
                                    />
                                </Field>

                                <Field
                                    label="Role"
                                    hint={
                                        cannotDemote
                                            ? "This is the cluster's last manager. Promote another node first."
                                            : 'Applies right away. Managers also run the cluster.'
                                    }
                                >
                                    <SearchSelect
                                        aria-label="Role"
                                        value={node.role}
                                        options={ROLE_OPTIONS}
                                        disabled={locked || cannotDemote}
                                        onValueChange={setRole}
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
                                Save labels
                            </Button>
                        </SheetFooter>
                    </>
                )}
            </SheetContent>
        </Sheet>
    );
}
