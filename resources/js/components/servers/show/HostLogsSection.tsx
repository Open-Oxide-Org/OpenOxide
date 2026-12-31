import { CalendarClock, Clock, Cog, History, MemoryStick, Pause, Play, RefreshCw, SignalHigh } from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import { cn } from '../../../lib/utils';
import { ToolbarButton, ToolbarMenu, ToolbarSearch } from '../../ListKit';
import { allOption, dotOption, iconOption } from '../../shared/OptionIcons';
import { LogViewer } from '../../services/LogViewer';
import { Button } from '../../ui/button';
import { Segments } from './FirewallControls';
import { journalRows } from './logs/journalRows';
import { useHostLogs } from './logs/useHostLogs';
import { toast } from '../../../lib/toast';
import { useLogUnits } from './logs/useLogUnits';

type Source = 'system' | 'kernel' | 'auth' | 'unit';
type Priority = 'all' | 'critical' | 'error' | 'warning' | 'notice' | 'info';
type Range = 'quarter_hour' | 'hour' | 'six_hours' | 'day' | 'week' | 'all';

const SOURCES: { value: Source; label: string; title: string }[] = [
    { value: 'system', label: 'System', title: 'Everything in the journal' },
    { value: 'kernel', label: 'Kernel', title: 'Kernel messages' },
    { value: 'auth', label: 'Auth', title: 'SSH, sudo and logins' },
    { value: 'unit', label: 'Unit', title: 'One systemd unit' },
];

const PRIORITIES = [
    allOption<Priority>('all', 'Any priority', SignalHigh),
    { ...dotOption('critical', 'Critical', 'danger'), value: 'critical' as const },
    { ...dotOption('error', 'Error and worse', 'danger'), value: 'error' as const },
    { ...dotOption('warning', 'Warning and worse', 'warning'), value: 'warning' as const },
    { ...dotOption('notice', 'Notice and worse', 'info'), value: 'notice' as const },
    { ...dotOption('info', 'Info and worse', 'muted'), value: 'info' as const },
];

const RANGES = [
    iconOption<Range>('all', 'All time', History),
    iconOption<Range>('quarter_hour', 'Last 15 minutes', Clock),
    iconOption<Range>('hour', 'Last hour', Clock),
    iconOption<Range>('six_hours', 'Last 6 hours', Clock),
    iconOption<Range>('day', 'Last 24 hours', CalendarClock),
    iconOption<Range>('week', 'Last 7 days', CalendarClock),
];

const SEARCH_DELAY_MS = 400;

/** Mounted only while the section is open, which is what ends the following. */
export function HostLogsSection({ serverId }: { serverId: number }) {
    const [source, setSource] = useState<Source>('system');
    const [unit, setUnit] = useState('');
    const [priority, setPriority] = useState<Priority>('all');
    const [range, setRange] = useState<Range>('day');
    const [search, setSearch] = useState('');
    const [searched, setSearched] = useState('');
    const [oom, setOom] = useState(false);
    const [follow, setFollow] = useState(false);
    const units = useLogUnits(serverId, source === 'unit');

    useEffect(() => {
        const timer = window.setTimeout(() => setSearched(search.trim()), SEARCH_DELAY_MS);
        return () => window.clearTimeout(timer);
    }, [search]);

    const params = useMemo(() => {
        if (source === 'unit' && !unit) return null;
        const query = new URLSearchParams({ source });
        if (source === 'unit') query.set('unit', unit);
        if (priority !== 'all') query.set('priority', priority);
        if (range !== 'all') query.set('range', range);
        if (oom) query.set('preset', 'oom_kills');
        else if (searched) query.set('search', searched);
        return query.toString();
    }, [source, unit, priority, range, searched, oom]);

    const { logs, error, loading, reload, older } = useHostLogs(serverId, params, follow, () => {
        setFollow(false);
        toast.error('Live updates stopped. Following the journal needs a host that allows shells.');
    });

    const { text, rows } = useMemo(() => journalRows(logs?.entries ?? []), [logs]);

    // Kernel and systemd both report kills, so the preset looks everywhere.
    const toggleOom = () => {
        if (!oom) {
            setSource('system');
            setPriority('all');
            setRange('week');
            setSearch('');
            setSearched('');
        }
        setOom(!oom);
    };

    return (
        <div className="-m-1 flex min-h-0 flex-1 flex-col gap-4 p-1">
            <div className="flex shrink-0 flex-wrap items-center gap-2">
                <Segments
                    label="Source"
                    value={source}
                    onChange={(next) => {
                        setSource(next);
                        setOom(false);
                    }}
                    className="h-8"
                    buttonClassName="px-3 max-sm:px-2.5"
                    options={SOURCES}
                />
                {source === 'unit' && (
                    <ToolbarMenu
                        title="Unit"
                        icon={Cog}
                        searchable
                        value={unit}
                        options={[iconOption('', 'Pick a unit', Cog), ...units.map((u) => iconOption(u, u, Cog))]}
                        onChange={setUnit}
                        active={unit !== ''}
                    />
                )}
                <ToolbarMenu
                    title="Priority"
                    icon={SignalHigh}
                    value={priority}
                    options={PRIORITIES}
                    onChange={setPriority}
                    active={priority !== 'all'}
                />
                <ToolbarMenu title="Time range" icon={Clock} value={range} options={RANGES} onChange={setRange} />
                <ToolbarSearch
                    value={search}
                    onChange={(next) => {
                        setSearch(next);
                        if (next) setOom(false);
                    }}
                    placeholder="Search the journal…"
                    clearable
                />
                <ToolbarButton
                    icon={MemoryStick}
                    label="OOM kills"
                    title="Processes killed for running out of memory"
                    aria-pressed={oom}
                    active={oom}
                    onClick={toggleOom}
                    className="ml-auto aria-pressed:border-foreground/40"
                />
            </div>

            {error && logs && (
                <p role="status" className="shrink-0 text-xs text-warning">
                    {error} Showing the last reading.
                </p>
            )}

            <div className="flex min-h-80 flex-1 flex-col overflow-hidden rounded-xl border border-border/70 bg-card/40">
                <LogViewer
                    className="flex-1"
                    logs={text}
                    older={older}
                    live={follow}
                    journal={rows}
                    emptyText={
                        <EmptyLogs
                            needsUnit={params === null}
                            loading={loading}
                            error={error}
                            volatile={logs?.volatile ?? false}
                            onRetry={reload}
                        />
                    }
                    actions={
                        <>
                            <Button
                                type="button"
                                variant="ghost"
                                size="icon-sm"
                                aria-label={follow ? 'Stop live updates' : 'Live updates'}
                                title={follow ? 'Stop live updates' : 'Live updates'}
                                aria-pressed={follow}
                                className="aria-pressed:bg-muted aria-pressed:text-foreground"
                                disabled={params === null}
                                onClick={() => setFollow(!follow)}
                            >
                                {follow ? <Pause className="size-3.5" /> : <Play className="size-3.5" />}
                            </Button>
                            <Button
                                type="button"
                                variant="ghost"
                                size="icon-sm"
                                aria-label="Refresh"
                                title="Refresh"
                                disabled={params === null || loading}
                                onClick={reload}
                            >
                                <RefreshCw className={cn('size-3.5', loading && 'animate-spin')} />
                            </Button>
                        </>
                    }
                />
            </div>
        </div>
    );
}

function EmptyLogs({
    needsUnit,
    loading,
    error,
    volatile,
    onRetry,
}: {
    needsUnit: boolean;
    loading: boolean;
    error: string | null;
    volatile: boolean;
    onRetry: () => void;
}) {
    if (needsUnit) return 'Pick a unit to read its logs.';
    if (loading) return 'Reading the journal…';
    if (error) {
        return (
            <span className="flex flex-wrap items-center gap-3">
                {error}
                <Button type="button" variant="outline" size="sm" onClick={onRetry}>
                    Try again
                </Button>
            </span>
        );
    }
    return (
        <>
            No entries match these filters.
            {volatile && (
                <span className="mt-1 block">
                    This server keeps its journal in memory, so nothing from before the last reboot is available.
                </span>
            )}
        </>
    );
}
