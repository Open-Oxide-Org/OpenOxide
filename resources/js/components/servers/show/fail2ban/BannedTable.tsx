import { Clock, Globe, LockOpen, ShieldBan, ShieldCheck } from 'lucide-react';
import { DataTable, PaginationFooter, RowAction, TableEmpty, Td, Th, Tr, usePagination } from '../../../ui/table';
import type { Ban } from './types';

/** Fewer rows than the first page holds need no pager. */
const PAGE = 15;

export type BanRow = Ban & { jail: string };

export function BannedTable({
    rows,
    total,
    busy,
    onUnban,
}: {
    rows: BanRow[];
    total: number;
    busy: boolean;
    onUnban: (row: BanRow) => void;
}) {
    const pagination = usePagination(rows, 'server-fail2ban-banned');

    if (rows.length === 0) {
        return (
            <TableEmpty
                icon={<ShieldCheck className="size-8" strokeWidth={1.5} />}
                title={total > 0 ? 'No addresses match' : 'No banned addresses'}
                hint={total > 0 ? 'Try a different search or jail.' : 'They appear here once a jail bans them.'}
            />
        );
    }

    return (
        <DataTable
            storageKey="server-fail2ban-banned-split"
            minWidth={0}
            footer={rows.length > PAGE && <PaginationFooter pagination={pagination} noun="ban" />}
            head={
                <>
                    <Th first icon={<Globe className="size-3.5" />}>
                        Address
                    </Th>
                    <Th
                        width={120}
                        icon={<ShieldBan className="size-3.5 @max-md:hidden" />}
                        className="@max-md:w-24! @max-md:min-w-0!"
                    >
                        Jail
                    </Th>
                    <Th width={170} icon={<Clock className="size-3.5" />} className="@max-lg:hidden">
                        <span title="Host time">Banned until</span>
                    </Th>
                    <Th width={64} className="@max-md:w-13! @max-md:min-w-0!">
                        Actions
                    </Th>
                </>
            }
        >
            {pagination.paged.map((row) => (
                <Tr key={`${row.jail}-${row.ip}`}>
                    <Td first mono height={44}>
                        <Globe aria-hidden className="size-3.5 shrink-0 text-muted-foreground @max-md:hidden" />
                        <span className="truncate" title={row.ip}>
                            {row.ip}
                        </span>
                    </Td>
                    <Td muted height={44}>
                        <ShieldBan aria-hidden className="size-3.5 shrink-0" />
                        <span className="truncate" title={row.jail}>
                            {row.jail}
                        </span>
                    </Td>
                    <Td mono muted height={44} className="@max-lg:hidden">
                        {row.permanent ? 'Permanent' : (row.until ?? '—')}
                    </Td>
                    <Td height={44}>
                        <RowAction
                            label={`Unban ${row.ip} from ${row.jail}`}
                            disabled={busy}
                            onClick={() => onUnban(row)}
                        >
                            <LockOpen className="size-3.5" />
                        </RowAction>
                    </Td>
                </Tr>
            ))}
        </DataTable>
    );
}
