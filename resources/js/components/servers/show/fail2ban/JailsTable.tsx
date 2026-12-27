import { Ban, FileText, Info, ScrollText, ShieldBan } from 'lucide-react';
import { DataTable, RowAction, RowActions, TableEmpty, Td, Th, Tr } from '../../../ui/table';
import { DotLabel } from '../../swarmShared';
import type { Jail } from './types';

const SOURCE = {
    files: { label: 'Log file', icon: FileText },
    journal: { label: 'Journal', icon: ScrollText },
    unknown: { label: '—', icon: FileText },
} as const;

export function JailsTable({
    jails,
    total,
    panelKnown,
    onOpen,
    onBan,
}: {
    jails: Jail[];
    total: number;
    /** Whether the panel knows its own address, and so whether a jail could ban it. */
    panelKnown: boolean;
    onOpen: (jail: string) => void;
    onBan: (jail: string) => void;
}) {
    if (jails.length === 0) {
        return (
            <TableEmpty
                icon={<ShieldBan className="size-8" strokeWidth={1.5} />}
                title={total > 0 ? 'No jails match' : 'No jails enabled'}
                hint={total > 0 ? 'Try a different search or jail.' : undefined}
            />
        );
    }

    return (
        <DataTable
            storageKey="server-fail2ban-jails"
            className="min-h-40 flex-initial"
            minWidth={0}
            head={
                <>
                    <Th first icon={<ShieldBan className="size-3.5" />}>
                        Jail
                    </Th>
                    <Th width={150} className="max-sm:w-20! max-sm:min-w-0!">
                        Banned
                    </Th>
                    <Th width={150} className="max-md:hidden">
                        Failed
                    </Th>
                    <Th width={170} className="max-md:hidden">
                        Status
                    </Th>
                    <Th width={150} className="max-lg:hidden">
                        Log source
                    </Th>
                    <Th width={88} className="max-sm:w-20! max-sm:min-w-0!">
                        Actions
                    </Th>
                </>
            }
        >
            {jails.map((jail) => {
                const source = SOURCE[jail.source.kind];

                return (
                    <Tr key={jail.name}>
                        <Td first mono height={44}>
                            <ShieldBan aria-hidden className="size-3.5 shrink-0 text-muted-foreground max-sm:hidden" />
                            <span className="truncate" title={jail.name}>
                                {jail.name}
                            </span>
                        </Td>
                        <Td mono height={44}>
                            <Tally now={jail.currently_banned} total={jail.total_banned} />
                        </Td>
                        <Td mono height={44} className="max-md:hidden">
                            <Tally now={jail.currently_failed} total={jail.total_failed} />
                        </Td>
                        <Td muted height={44} className="max-md:hidden">
                            {panelKnown && !jail.panel_whitelisted ? (
                                <DotLabel tone="warning" className="text-xs">
                                    Can ban panel
                                </DotLabel>
                            ) : (
                                <DotLabel tone="success" className="text-xs">
                                    Active
                                </DotLabel>
                            )}
                        </Td>
                        <Td muted height={44} className="max-lg:hidden">
                            <source.icon aria-hidden className="size-3.5 shrink-0" />
                            <span className="truncate" title={jail.source.detail}>
                                {source.label}
                            </span>
                        </Td>
                        <Td height={44}>
                            <RowActions>
                                <RowAction label={`Settings of ${jail.name}`} onClick={() => onOpen(jail.name)}>
                                    <Info className="size-3.5" />
                                </RowAction>
                                <RowAction label={`Ban an address in ${jail.name}`} onClick={() => onBan(jail.name)}>
                                    <Ban className="size-3.5" />
                                </RowAction>
                            </RowActions>
                        </Td>
                    </Tr>
                );
            })}
        </DataTable>
    );
}

/** What holds right now, and the total since the jail started. */
function Tally({ now, total }: { now: number; total: number }) {
    return (
        <span className="truncate tabular-nums">
            {now.toLocaleString()}
            <span className="text-muted-foreground max-sm:hidden"> / {total.toLocaleString()} total</span>
        </span>
    );
}
