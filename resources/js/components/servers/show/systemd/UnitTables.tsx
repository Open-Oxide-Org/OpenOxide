import { Lock } from 'lucide-react';
import { useEffect } from 'react';
import { cn } from '../../../../lib/utils';
import { DOT_CLASS } from '../../../ui/dot-label';
import { DataTable, PaginationFooter, Td, Th, Tr, usePagination } from '../../../ui/table';
import { formatSize } from '../MetricCharts';
import { formatElapsed } from '../processes/processes';
import { formatTimerTime, protectionLabel, STATE_TONES, type Timer, type Unit, type UnitAction } from './systemd';
import { type UnitDocument, UnitMenu } from './UnitMenu';

const ROW = 36;

interface RowHandlers {
    busy: string | null;
    onAction: (unit: Unit, action: UnitAction) => void;
    onOpen: (unit: Unit, document: UnitDocument) => void;
}

const hidden = { wide: 'max-lg:hidden', wider: 'max-xl:hidden' };

function NameCell({ unit }: { unit: Unit }) {
    const state = `${unit.active_state} (${unit.sub_state})`;
    return (
        <Td first height={ROW}>
            <span
                role="img"
                aria-label={state}
                title={state}
                className={cn('size-2 shrink-0 rounded-full', DOT_CLASS[STATE_TONES[unit.active_state]])}
            />
            <span title={unit.description || unit.name} className="truncate font-medium text-foreground">
                {unit.name}
            </span>
            {unit.protection && (
                <span
                    role="img"
                    aria-label={`Critical: ${protectionLabel(unit.protection)}`}
                    title={`Critical: ${protectionLabel(unit.protection)}`}
                    className="shrink-0 text-warning/80"
                >
                    <Lock className="size-3" />
                </span>
            )}
        </Td>
    );
}

function MenuCell({ unit, busy, onAction, onOpen }: RowHandlers & { unit: Unit }) {
    return (
        <Td height={ROW} className="py-0!">
            <UnitMenu
                unit={unit}
                busy={busy !== null}
                onAction={(action) => onAction(unit, action)}
                onOpen={(document) => onOpen(unit, document)}
            />
        </Td>
    );
}

export function UnitTable({
    rows,
    search,
    brief,
    ...handlers
}: RowHandlers & { rows: Unit[]; search: string; brief: boolean }) {
    const pagination = usePagination(rows, 'server-systemd-units', 50);
    const { setPage } = pagination;
    useEffect(() => setPage(1), [search, setPage]);

    return (
        <DataTable
            storageKey="server-systemd-units"
            minWidth={0}
            footer={<PaginationFooter pagination={pagination} noun="unit" plural="units" />}
            head={
                <>
                    <Th first>Name</Th>
                    <Th width={110} className={hidden.wide}>
                        Enabled
                    </Th>
                    <Th width={110} align="right" className={hidden.wide}>
                        Memory
                    </Th>
                    <Th width={100} align="right" className={hidden.wider}>
                        Restarts
                    </Th>
                    <Th width={100} className={hidden.wider}>
                        Uptime
                    </Th>
                    <Th width={60} minWidth={60}>
                        Actions
                    </Th>
                </>
            }
        >
            {pagination.paged.map((unit) => (
                <Tr key={unit.name}>
                    <NameCell unit={unit} />
                    <Td muted height={ROW} className={hidden.wide}>
                        {brief ? '—' : unit.enable_state}
                    </Td>
                    <Td muted align="right" height={ROW} className={hidden.wide}>
                        {unit.memory_bytes === null ? '—' : formatSize(unit.memory_bytes)}
                    </Td>
                    <Td muted align="right" height={ROW} className={hidden.wider}>
                        {unit.restarts ?? '—'}
                    </Td>
                    <Td muted height={ROW} className={hidden.wider}>
                        {unit.uptime_seconds === null ? '—' : formatElapsed(unit.uptime_seconds)}
                    </Td>
                    <MenuCell unit={unit} {...handlers} />
                </Tr>
            ))}
        </DataTable>
    );
}

export function TimerTable({
    rows,
    search,
    brief,
    ...handlers
}: RowHandlers & { rows: Timer[]; search: string; brief: boolean }) {
    const pagination = usePagination(rows, 'server-systemd-timers', 50);
    const { setPage } = pagination;
    useEffect(() => setPage(1), [search, setPage]);

    return (
        <DataTable
            storageKey="server-systemd-timers"
            minWidth={0}
            footer={<PaginationFooter pagination={pagination} noun="timer" plural="timers" />}
            head={
                <>
                    <Th first>Name</Th>
                    <Th width={110} className={hidden.wide}>
                        Enabled
                    </Th>
                    <Th className={hidden.wider}>Activates</Th>
                    <Th width={150}>Next run</Th>
                    <Th width={150} className={hidden.wide}>
                        Last run
                    </Th>
                    <Th width={60} minWidth={60}>
                        Actions
                    </Th>
                </>
            }
        >
            {pagination.paged.map((timer) => (
                <Tr key={timer.name}>
                    <NameCell unit={timer} />
                    <Td muted height={ROW} className={hidden.wide}>
                        {brief ? '—' : timer.enable_state}
                    </Td>
                    <Td muted height={ROW} className={hidden.wider}>
                        <span className="truncate" title={timer.activates ?? undefined}>
                            {timer.activates ?? '—'}
                        </span>
                    </Td>
                    <Td muted height={ROW}>
                        {formatTimerTime(timer.next)}
                    </Td>
                    <Td muted height={ROW} className={hidden.wide}>
                        {formatTimerTime(timer.last)}
                    </Td>
                    <MenuCell unit={timer} {...handlers} />
                </Tr>
            ))}
        </DataTable>
    );
}
