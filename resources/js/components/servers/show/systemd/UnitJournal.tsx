import { RefreshCw } from 'lucide-react';
import { useMemo } from 'react';
import { cn } from '../../../../lib/utils';
import { LogViewer } from '../../../services/LogViewer';
import { Button } from '../../../ui/button';
import { journalRows } from '../logs/journalRows';
import { useHostLogs } from '../logs/useHostLogs';

/** A unit's journal, newest entries first loaded and older ones read on the way up. */
export function UnitJournal({ serverId, name }: { serverId: number; name: string }) {
    const params = useMemo(() => new URLSearchParams({ source: 'unit', unit: name }).toString(), [name]);
    const { logs, error, loading, reload, older } = useHostLogs(serverId, params, false);
    const { text, rows } = useMemo(() => journalRows(logs?.entries ?? []), [logs]);

    return (
        <LogViewer
            logs={text}
            journal={rows}
            older={older}
            emptyText={error ?? (loading ? 'Reading…' : 'Nothing to show.')}
            className="min-h-0 flex-1"
            actions={
                <Button
                    type="button"
                    variant="ghost"
                    size="icon-sm"
                    aria-label="Refresh"
                    title="Refresh"
                    disabled={loading}
                    onClick={reload}
                >
                    <RefreshCw className={cn('size-3.5', loading && 'animate-spin')} />
                </Button>
            }
        />
    );
}
