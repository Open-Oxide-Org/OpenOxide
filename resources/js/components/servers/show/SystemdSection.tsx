import { RefreshCw, SearchX, ServerOff, TriangleAlert } from 'lucide-react';
import { useState } from 'react';
import { createPortal } from 'react-dom';
import { cn } from '../../../lib/utils';
import { ConfirmDialog, ToolbarButton, ToolbarSearch } from '../../ListKit';
import { Button } from '../../ui/button';
import { TableEmpty } from '../../ui/table';
import { Segments } from './FirewallControls';
import {
    matching,
    needsAcknowledgement,
    protectionLabel,
    type Timer,
    type Unit,
    type UnitAction,
} from './systemd/systemd';
import { type OpenUnit, UnitSheet } from './systemd/UnitSheet';
import { TimerTable, UnitTable } from './systemd/UnitTables';
import { useUnitAction, useUnitReading } from './systemd/useSystemd';

type View = 'units' | 'timers';

const CONFIRMED: Partial<Record<UnitAction, string>> = { stop: 'Stop', restart: 'Restart', disable: 'Disable' };

export function SystemdSection({ serverId, headerSlot }: { serverId: number; headerSlot: HTMLElement | null }) {
    const [view, setView] = useState<View>('units');
    const [search, setSearch] = useState('');
    const [open, setOpen] = useState<OpenUnit | null>(null);
    const [pending, setPending] = useState<{ unit: Unit; action: UnitAction } | null>(null);
    const units = useUnitReading<{ units: Unit[] }>(`/servers/${serverId}/systemd/units`, view === 'units');
    const timers = useUnitReading<{ timers: Timer[] }>(`/servers/${serverId}/systemd/timers`, view === 'timers');
    const reading = view === 'units' ? units : timers;
    const { run, running } = useUnitAction(serverId, reading.reload);

    const all: Unit[] | null = view === 'units' ? (units.report?.units ?? null) : (timers.report?.timers ?? null);
    const unitRows = matching(units.report?.units ?? [], search);
    const timerRows = matching(timers.report?.timers ?? [], search);
    const shown = view === 'units' ? unitRows.length : timerRows.length;

    const handlers = {
        busy: running,
        onAction: (unit: Unit, action: UnitAction) =>
            CONFIRMED[action] ? setPending({ unit, action }) : void run(unit, action),
        onOpen: (unit: Unit, document: OpenUnit['document']) => setOpen({ name: unit.name, document }),
    };
    const critical = pending && needsAcknowledgement(pending.unit, pending.action) ? pending.unit.protection : null;

    return (
        <div className="-m-1 flex min-h-0 flex-1 flex-col gap-4 p-1">
            {headerSlot &&
                createPortal(
                    <ToolbarButton
                        icon={RefreshCw}
                        aria-label="Refresh"
                        title="Refresh"
                        disabled={reading.loading}
                        onClick={reading.reload}
                        className={cn('size-8 justify-center p-0', reading.loading && '[&_svg]:animate-spin')}
                    />,
                    headerSlot,
                )}

            <div className="flex shrink-0 flex-wrap items-center gap-2">
                <Segments<View>
                    label="View"
                    value={view}
                    onChange={setView}
                    className="h-8"
                    buttonClassName="px-3"
                    options={[
                        { value: 'units', label: 'Units' },
                        { value: 'timers', label: 'Timers' },
                    ]}
                />
                <ToolbarSearch
                    value={search}
                    onChange={setSearch}
                    placeholder="Search name or description…"
                    clearable
                />
            </div>

            {all && reading.reason && (
                <p role="status" className="flex shrink-0 items-center gap-1.5 text-xs text-warning">
                    <TriangleAlert aria-hidden className="size-3.5 shrink-0" />
                    {reading.reason} Showing the last reading.
                </p>
            )}

            {!all ? (
                reading.reason ? (
                    <TableEmpty
                        className="flex-1"
                        icon={<ServerOff className="size-8" strokeWidth={1.5} />}
                        title={view === 'units' ? 'Units unavailable' : 'Timers unavailable'}
                        hint={reading.reason}
                        action={
                            <Button
                                type="button"
                                variant="outline"
                                size="sm"
                                disabled={reading.loading}
                                onClick={reading.reload}
                            >
                                Try again
                            </Button>
                        }
                    />
                ) : (
                    <TableEmpty className="flex-1" title="Reading systemd…" />
                )
            ) : shown === 0 ? (
                <TableEmpty
                    className="flex-1"
                    icon={<SearchX className="size-8" strokeWidth={1.5} />}
                    title={search ? 'Nothing matches' : view === 'units' ? 'No units' : 'No timers'}
                />
            ) : view === 'units' ? (
                <UnitTable rows={unitRows} search={search} brief={units.brief} {...handlers} />
            ) : (
                <TimerTable rows={timerRows} search={search} brief={timers.brief} {...handlers} />
            )}

            <UnitSheet serverId={serverId} target={open} onClose={() => setOpen(null)} />
            <ConfirmDialog
                open={pending !== null}
                onClose={() => setPending(null)}
                onConfirm={() => {
                    if (pending) void run(pending.unit, pending.action, critical !== null);
                }}
                title={pending ? `${CONFIRMED[pending.action]} ${pending.unit.name}?` : ''}
                description={pending?.unit.description ?? ''}
                confirmLabel={pending ? CONFIRMED[pending.action] : undefined}
            >
                {critical && (
                    <p
                        role="alert"
                        className="mt-3 flex gap-2 rounded-md bg-danger-bg px-3 py-2 text-xs leading-relaxed text-danger"
                    >
                        <TriangleAlert aria-hidden className="mt-0.5 size-3.5 shrink-0" />
                        <span>
                            This is {protectionLabel(critical)}. Restarting it can cut off access to this server.
                        </span>
                    </p>
                )}
            </ConfirmDialog>
        </div>
    );
}
