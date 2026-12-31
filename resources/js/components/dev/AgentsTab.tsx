import { useState } from 'react';
import { filterHostSpans, HOST_FILTERS, type HostFilter, type Span } from '../../lib/devInspector';
import { cn } from '../../lib/utils';
import { FilterMenu } from '../ListKit';
import { DOT_CLASS, DotLabel, type DotTone } from '../ui/dot-label';
import { Td, Tr } from '../ui/table';
import { api, useVisiblePoll } from './api';
import { ServerLabel } from './ServerLabel';
import { Col, Empty, Section, SpanTable, Table } from './SpanTable';

export interface AgentServer {
    id: number;
    name: string;
    host: string;
    /** `Server::shown_status`: offline once the agent it relies on is lost. */
    status: 'pending' | 'online' | 'offline';
    osInfo: string | null;
    transport: string;
    live: boolean;
    path: 'direct' | 'relay' | null;
    rttMs: number | null;
}

const TRANSPORTS: { id: HostFilter; tone: DotTone; about: string }[] = [
    { id: 'agent_task', tone: 'success', about: 'Long work the agent runs and reports on' },
    { id: 'agent_rpc', tone: 'success', about: 'A call over this process’s own link' },
    { id: 'mailbox', tone: 'info', about: 'Passed to the process holding the link' },
    { id: 'ssh_fallback', tone: 'warning', about: 'Run over SSH instead of the agent' },
];

const filterLabel = (value: HostFilter) => (value === 'all' ? 'All transports' : value === 'errors' ? 'Errors' : value);

const OUTCOME_TONES: Record<string, DotTone> = { ok: 'success', err: 'danger' };

export function useAgentServers(every: number) {
    const [servers, setServers] = useState<AgentServer[]>([]);
    useVisiblePoll(async () => {
        setServers((await api<{ servers: AgentServer[] }>('/dev/inspector/agents')).servers);
    }, every);
    return servers;
}

const rtt = (ms: number | string | null | undefined) => (ms == null ? '—' : Number(ms) < 1 ? '<1 ms' : `${ms} ms`);

function PathLabel({ path }: { path?: string | null }) {
    if (path === 'direct') return <DotLabel tone="success">Direct</DotLabel>;
    if (path === 'relay') return <DotLabel tone="info">Relay</DotLabel>;
    return <span className="truncate">{path ?? '—'}</span>;
}

export function AgentsTab({ spans, onOpen }: { spans: Span[]; onOpen: (traceId: string) => void }) {
    const servers = useAgentServers(3000);
    const [filter, setFilter] = useState<HostFilter>('all');
    const shown = filterHostSpans(spans, filter);
    const options = HOST_FILTERS.map((value) => ({
        value,
        label: filterLabel(value),
        detail: String(filterHostSpans(spans, value).length),
        inlineDetail: true,
    }));

    return (
        <div className="flex shrink-0 flex-col gap-6">
            <Section title="Links" count={servers.length}>
                {servers.length === 0 ? (
                    <Empty title="No servers" />
                ) : (
                    <Table
                        minWidth={690}
                        head={
                            <>
                                <Col first>Server</Col>
                                <Col width={110}>Set to</Col>
                                <Col width={150}>Path</Col>
                                <Col width={90}>RTT</Col>
                                <Col width={80}>Calls</Col>
                            </>
                        }
                    >
                        {servers.map((server) => (
                            <Tr key={server.id}>
                                <Td first height={40}>
                                    <ServerLabel servers={servers} id={server.id} />
                                </Td>
                                <Td height={40} muted>
                                    {server.transport}
                                </Td>
                                <Td height={40}>
                                    {server.path ? (
                                        <PathLabel path={server.path} />
                                    ) : (
                                        <DotLabel tone="muted" className="text-muted-foreground">
                                            {server.live ? 'Linked elsewhere' : 'No link'}
                                        </DotLabel>
                                    )}
                                </Td>
                                <Td height={40}>{rtt(server.rttMs)}</Td>
                                <Td height={40}>
                                    {
                                        spans.filter(
                                            (span) => span.attributes['openoxide.server_id'] === String(server.id),
                                        ).length
                                    }
                                </Td>
                            </Tr>
                        ))}
                    </Table>
                )}
            </Section>

            <Section
                title="Host operations"
                action={<FilterMenu title="Transport" value={filter} options={options} onChange={setFilter} />}
            >
                <div className="grid grid-cols-2 gap-px overflow-hidden rounded-xl border border-border/70 bg-border/70 xl:grid-cols-4">
                    {TRANSPORTS.map(({ id, tone, about }) => (
                        <button
                            key={id}
                            type="button"
                            aria-pressed={filter === id}
                            onClick={() => setFilter(filter === id ? 'all' : id)}
                            className="group cursor-pointer bg-background text-left outline-none focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset"
                        >
                            <span className="flex h-full flex-col gap-1 bg-card/40 px-4 py-3 transition-colors group-hover:bg-accent/60 group-aria-pressed:bg-accent">
                                <span className="flex items-center gap-2 font-mono text-xs text-foreground">
                                    <span
                                        aria-hidden
                                        className={cn('size-1.5 shrink-0 rounded-full', DOT_CLASS[tone])}
                                    />
                                    <span className="min-w-0 flex-1 truncate">{id}</span>
                                    <span className="font-sans text-sm font-semibold tabular-nums">
                                        {filterHostSpans(spans, id).length}
                                    </span>
                                </span>
                                <span className="text-xs text-muted-foreground">{about}</span>
                            </span>
                        </button>
                    ))}
                </div>
                <SpanTable
                    spans={[...shown].reverse().slice(0, 100)}
                    label={{ title: 'Operation', cell: (span) => span.name, hover: (span) => span.name }}
                    columns={[
                        {
                            title: 'Transport',
                            width: 115,
                            mono: true,
                            cell: (s) => s.attributes['openoxide.transport'],
                        },
                        {
                            title: 'Server',
                            width: 190,
                            cell: (s) => {
                                const id = s.attributes['openoxide.server_id'];
                                return id ? <ServerLabel servers={servers} id={id} /> : '—';
                            },
                        },
                        { title: 'Path', width: 85, cell: (s) => <PathLabel path={s.attributes['openoxide.path']} /> },
                        { title: 'RTT', width: 75, cell: (s) => rtt(s.attributes['openoxide.rtt_ms']) },
                        { title: 'Calls', width: 65, cell: (s) => s.attributes['openoxide.calls'] },
                        {
                            title: 'Outcome',
                            width: 95,
                            cell: ({ attributes: { 'openoxide.outcome': outcome } }) =>
                                outcome ? <DotLabel tone={OUTCOME_TONES[outcome] ?? 'muted'}>{outcome}</DotLabel> : '—',
                        },
                        { title: 'Reason', width: 115, cell: (s) => s.attributes['openoxide.reason'] ?? '—' },
                    ]}
                    empty={filter === 'all' ? 'No host operations yet' : `Nothing under ${filterLabel(filter)}`}
                    onOpen={onOpen}
                />
            </Section>
        </div>
    );
}
