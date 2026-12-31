import { Activity, Server } from 'lucide-react';
import { useRef, useState } from 'react';
import {
    clock,
    durationTone,
    formatUs,
    type HostSummary,
    hostSummaries,
    type Span,
    type SpanKind,
    splitName,
    type TraceSummary,
    urlTarget,
} from '../../lib/devInspector';
import { cn } from '../../lib/utils';
import { ClearFilters, FilterMenu, Toolbar, ToolbarSearch } from '../ListKit';
import { allOption, dotOption } from '../shared/OptionIcons';
import { DotLabel } from '../ui/dot-label';
import { Sheet, SheetContent, SheetTitle } from '../ui/sheet';
import { DataTable, Td, Tr } from '../ui/table';
import { type AgentServer, useAgentServers } from './AgentsTab';
import { ServerIcons } from './ServerLabel';
import { KIND_BADGES, Verb } from './semantic';
import { Col, Empty } from './SpanTable';
import { TraceDetail } from './TraceDetail';
import { STATUS_TEXT, traceStatus } from './traceStatus';

const kindOption = <T extends SpanKind>(value: T, label: string) => {
    const { icon: Icon, color } = KIND_BADGES[value];
    return { value, label, icon: <Icon className={color} /> };
};

const KINDS = [
    allOption('all', 'All but ticks', Activity),
    kindOption('request', 'Requests'),
    kindOption('job', 'Jobs'),
    kindOption('host_op', 'Host operations'),
    kindOption('tick', 'Ticks'),
];
type KindFilter = 'all' | 'request' | 'job' | 'host_op' | 'tick';

// Dots are the ones the Status and Duration columns give the same rows.
const STATUSES = [
    dotOption('all', 'Any status', 'muted'),
    dotOption('error', 'Errors', 'danger'),
    dotOption('running', 'In progress', 'info'),
];
type StatusFilter = 'all' | 'error' | 'running';

const SPEEDS = [
    dotOption('0', 'Any duration', 'muted'),
    dotOption('100', 'Over 100 ms', 'success'),
    dotOption('500', 'Over 500 ms', 'warning'),
    dotOption('2000', 'Over 2 s', 'danger'),
];
type Speed = '0' | '100' | '500' | '2000';

export function TracesTab({
    traces,
    hostSpans,
    httpSpans,
    cacheSpans,
    selected,
    onSelect,
}: {
    traces: TraceSummary[];
    hostSpans: Span[];
    httpSpans: Span[];
    cacheSpans: Span[];
    selected: string | null;
    onSelect: (id: string | null) => void;
}) {
    const [search, setSearch] = useState('');
    const [kind, setKind] = useState<KindFilter>('all');
    const [status, setStatus] = useState<StatusFilter>('all');
    const [speed, setSpeed] = useState<Speed>('0');
    const drawer = useRef<HTMLDivElement>(null);
    // Kept while the drawer slides out, so it does not empty on the way.
    const last = useRef(selected);
    if (selected) last.current = selected;
    const open = last.current;
    const servers = useAgentServers(5000);
    const hosts = hostSummaries(hostSpans);
    // What a trace's own name leaves out: where a call went, or which key it read.
    const targets = new Map([
        ...cacheSpans.map((span) => [span.traceId, span.attributes['cache.key']] as const),
        ...httpSpans.map((span) => [span.traceId, span.attributes['url.full']] as const),
    ]);
    const filtered = search.trim() !== '' || kind !== 'all' || status !== 'all' || speed !== '0';

    const shown = traces
        .filter((trace) => {
            // A tick that did nothing wrong is noise until asked for.
            if (kind === 'all' && trace.kind === 'tick' && !trace.error) return false;
            if (kind === 'host_op' && trace.hostCalls === 0) return false;
            if (kind !== 'all' && kind !== 'host_op' && trace.kind !== kind) return false;
            if (status === 'error' && !trace.error) return false;
            if (status === 'running' && trace.complete) return false;
            if (trace.durationUs < Number(speed) * 1000) return false;
            return `${trace.name} ${trace.id}`.toLowerCase().includes(search.trim().toLowerCase());
        })
        .sort((a, b) => b.startUs - a.startUs)
        .slice(0, 200);

    return (
        <div className="flex shrink-0 flex-col gap-3">
            <Toolbar>
                <ToolbarSearch value={search} onChange={setSearch} placeholder="Search traces…" />
                <FilterMenu title="Kind" value={kind} options={KINDS} onChange={setKind} />
                <FilterMenu title="Status" value={status} options={STATUSES} onChange={setStatus} />
                <FilterMenu title="Duration" value={speed} options={SPEEDS} onChange={setSpeed} />
                {filtered && (
                    <ClearFilters
                        onClick={() => {
                            setSearch('');
                            setKind('all');
                            setStatus('all');
                            setSpeed('0');
                        }}
                    />
                )}
            </Toolbar>
            {shown.length === 0 ? (
                <Empty
                    title={filtered ? 'No trace matches the filters' : 'No traces yet'}
                    hint={filtered ? undefined : 'Use the panel and they appear here.'}
                />
            ) : (
                <div className="flex shrink-0 flex-col">
                    <DataTable
                        storageKey="dev-traces"
                        minWidth={1050}
                        className="lg:max-h-[max(26rem,calc(100dvh-19rem))]"
                        head={
                            <>
                                <Col first width={100}>
                                    Kind
                                </Col>
                                <Col>Trace</Col>
                                <Col width={110}>Status</Col>
                                <Col width={72}>Spans</Col>
                                <Col width={68}>SQL</Col>
                                <Col width={210}>Host / Transport</Col>
                                <Col width={100}>Duration</Col>
                                <Col width={100}>Time</Col>
                            </>
                        }
                    >
                        {shown.map((trace) => (
                            <TraceRow
                                key={trace.id}
                                trace={trace}
                                target={targets.get(trace.id)}
                                host={hosts.get(trace.id)}
                                servers={servers}
                                selected={selected === trace.id}
                                onSelect={() => onSelect(trace.id)}
                            />
                        ))}
                    </DataTable>
                </div>
            )}
            <Sheet open={selected !== null} onOpenChange={(next) => !next && onSelect(null)}>
                <SheetContent
                    showCloseButton={false}
                    // The panel itself: focusing its first button would pop that button's tooltip.
                    ref={drawer}
                    initialFocus={drawer}
                    className="outline-none sm:data-[side=right]:max-w-[min(64rem,calc(100%-1.5rem))]"
                >
                    <SheetTitle className="sr-only">Trace</SheetTitle>
                    {open && (
                        <TraceDetail
                            key={open}
                            id={open}
                            summary={traces.find((trace) => trace.id === open)}
                            onClose={() => onSelect(null)}
                        />
                    )}
                </SheetContent>
            </Sheet>
        </div>
    );
}

function TraceRow({
    trace,
    target,
    host,
    servers,
    selected,
    onSelect,
}: {
    trace: TraceSummary;
    /** The URL or cache key, for a trace named only by what it did. */
    target?: string;
    host?: HostSummary;
    servers: AgentServer[];
    selected: boolean;
    onSelect: () => void;
}) {
    const { verb, rest } = readable(trace, target);
    const { tone, label } = traceStatus(trace);
    const badge = KIND_BADGES[trace.kind];
    return (
        <Tr onClick={onSelect} selected={selected}>
            <Td first height={40}>
                <span className={cn('flex items-center gap-1.5 text-xs font-medium', badge.color)}>
                    <badge.icon aria-hidden className="size-3.5 shrink-0" />
                    {badge.label}
                </span>
            </Td>
            <Td height={40}>
                {/* The keyboard's way in: its click reaches the row. */}
                <button
                    type="button"
                    aria-haspopup="dialog"
                    title={verb ? `${verb} ${rest}` : rest}
                    className="flex max-w-full cursor-pointer items-center gap-2 rounded-sm text-left outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                >
                    {verb && <Verb verb={verb} http={trace.kind === 'request' || trace.kind === 'http'} />}
                    <span className="truncate font-mono text-xs">{rest}</span>
                </button>
            </Td>
            <Td height={40}>
                <DotLabel tone={tone} pulse={!trace.complete} title={label} className={STATUS_TEXT[tone]}>
                    {label}
                </DotLabel>
            </Td>
            <Td height={40} muted>
                {trace.spans}
            </Td>
            <Td height={40} muted>
                {trace.queries || '—'}
            </Td>
            <Td height={40}>
                <HostCell calls={trace.hostCalls} host={host} servers={servers} />
            </Td>
            <Td height={40} className={durationTone(trace.durationUs)}>
                {formatUs(trace.durationUs)}
            </Td>
            <Td height={40} muted>
                {clock(trace.startUs)}
            </Td>
        </Tr>
    );
}

function readable(trace: TraceSummary, target?: string): { verb: string | null; rest: string } {
    // An outgoing call is named only by its method.
    if (trace.kind === 'http') return { verb: trace.name, rest: urlTarget(target ?? 'outgoing request') };
    if (trace.kind === 'cache' && target) return { verb: null, rest: `${trace.name} ${target}` };
    return splitName(trace.name);
}

/** The first server reached and the transports used; `calls` alone once the feed has let the spans go. */
function HostCell({ calls, host, servers }: { calls: number; host?: HostSummary; servers: AgentServer[] }) {
    if (calls === 0) return <span className="text-muted-foreground">—</span>;

    const [first, ...others] = host?.serverIds ?? [];
    const server = servers.find((candidate) => String(candidate.id) === first);
    const name = server?.name ?? (first ? `#${first}` : null);
    const transports = host?.transports.join(', ') || `${calls} ${calls === 1 ? 'call' : 'calls'}`;
    const names = (host?.serverIds ?? []).map((id) => servers.find((s) => String(s.id) === id)?.name ?? `#${id}`);

    return (
        <span
            className="flex max-w-full min-w-0 items-center gap-1.5 text-xs"
            title={[names.join(', '), transports, `${calls} host ${calls === 1 ? 'call' : 'calls'}`]
                .filter(Boolean)
                .join(' · ')}
        >
            {server ? <ServerIcons server={server} /> : <Server aria-hidden className="size-3.5 shrink-0" />}
            {name && (
                <span className="truncate text-foreground">
                    {name}
                    {others.length > 0 && ` +${others.length}`}
                </span>
            )}
            <span
                className={cn(
                    'truncate font-mono text-[11px]',
                    host?.transports.includes('ssh_fallback')
                        ? 'text-amber-600 dark:text-amber-400'
                        : 'text-muted-foreground',
                )}
            >
                {transports}
            </span>
        </span>
    );
}
