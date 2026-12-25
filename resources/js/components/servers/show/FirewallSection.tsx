import {
    ArrowRightLeft,
    Ban,
    Check,
    CodeXml,
    Gauge,
    Globe,
    Loader2,
    Lock,
    MapPin,
    MessageSquare,
    Network,
    Plug,
    RefreshCw,
    Shield,
    ShieldCheck,
    ShieldOff,
    X,
} from 'lucide-react';
import { type ReactNode, useState } from 'react';
import { cn } from '../../../lib/utils';
import { FilterMenu, SlidingGroup, ToolbarButton, ToolbarSearch } from '../../ListKit';
import { allOption, dotOption } from '../../shared/OptionIcons';
import { Button } from '../../ui/button';
import { DataTable, TableEmpty, Td, Th, Tr } from '../../ui/table';
import { useInspection } from '../ServerSections';
import { FirewalldZones, IptablesRules, RawRules } from './FirewallRules';
import { parseFirewalld, parseIptables } from './firewallText';

interface FirewallReport {
    kind: 'ufw' | 'firewalld' | 'iptables' | 'none';
    active: boolean;
    rules: { to: string; action: string; from: string }[];
    lines: string[];
    listening: { protocol: 'tcp' | 'udp'; address: string; port: number }[];
}

const ACTIONS = {
    allow: { icon: Check, className: 'text-emerald-600 dark:text-emerald-400' },
    deny: { icon: Ban, className: 'text-rose-600 dark:text-rose-400' },
    reject: { icon: Ban, className: 'text-rose-600 dark:text-rose-400' },
    limit: { icon: Gauge, className: 'text-amber-600 dark:text-amber-400' },
} as const;

type Action = keyof typeof ACTIONS;
type View = 'rules' | 'listening';
type ActionFilter = 'all' | Action;
type ProtocolFilter = 'all' | 'tcp' | 'udp';

const ACTION_OPTIONS = [
    allOption<ActionFilter>('all', 'Any action', Shield),
    { ...dotOption('allow', 'Allow', 'success'), value: 'allow' as const },
    { ...dotOption('deny', 'Deny', 'danger'), value: 'deny' as const },
    { ...dotOption('reject', 'Reject', 'danger'), value: 'reject' as const },
    { ...dotOption('limit', 'Limit', 'warning'), value: 'limit' as const },
];

const PROTOCOL_OPTIONS = [
    allOption<ProtocolFilter>('all', 'Any protocol', ArrowRightLeft),
    { ...dotOption('tcp', 'TCP', 'info'), value: 'tcp' as const },
    { ...dotOption('udp', 'UDP', 'muted'), value: 'udp' as const },
];

/** Splits ufw's `80,443/tcp (v6)` target, and the `# note` it appends to the source. */
function parseRule(rule: FirewallReport['rules'][number]) {
    const target = /^([\d,:]+)(?:\/(tcp|udp))?(?=\s|$)(.*)$/.exec(rule.to);
    const [from, ...comment] = rule.from.split('# ');
    const verb = rule.action.split(' ')[0].toLowerCase();

    return {
        port: target ? `${target[1]}${target[3]}` : rule.to,
        protocol: (target?.[2] ?? 'any') as 'tcp' | 'udp' | 'any',
        verb: verb in ACTIONS ? (verb as Action) : null,
        action: rule.action,
        source: from.trim(),
        comment: comment.join('# ').trim(),
    };
}

const isLoopback = (address: string) => address.startsWith('127.') || address === '::1';

function RefreshButton({ loading, onClick }: { loading: boolean; onClick: () => void }) {
    return (
        <Button
            type="button"
            variant="outline"
            size="icon-sm"
            className="size-8"
            aria-label="Refresh"
            title="Refresh"
            onClick={onClick}
            disabled={loading}
        >
            <RefreshCw className={cn(loading && 'animate-spin')} />
        </Button>
    );
}

export function FirewallSection({ serverId, active }: { serverId: number; active: boolean }) {
    const { result, loading, reload } = useInspection<FirewallReport>(`/servers/${serverId}/firewall`, active);

    if (result === null) {
        return (
            <TableEmpty
                icon={<Loader2 className="size-8 animate-spin" strokeWidth={1.5} />}
                title="Asking the server…"
                hint="This runs over SSH and can take a few seconds."
            />
        );
    }
    if (result.state === 'unavailable') {
        return (
            <div className="flex flex-col gap-4">
                <div className="flex items-center justify-between">
                    <span className="flex shrink-0 items-center gap-2 text-[13px] font-medium whitespace-nowrap text-foreground">
                        <span aria-hidden className="size-1.5 rounded-full bg-muted-foreground/40" />
                        Firewall
                        <span className="font-normal text-muted-foreground">unavailable</span>
                    </span>
                    <RefreshButton loading={loading} onClick={reload} />
                </div>
                <TableEmpty title="Firewall could not be read" hint={result.reason} />
            </div>
        );
    }

    return <FirewallView report={result.report} loading={loading} onReload={reload} />;
}

function FirewallView({
    report,
    loading,
    onReload,
}: {
    report: FirewallReport;
    loading: boolean;
    onReload: () => void;
}) {
    const [view, setView] = useState<View>('rules');
    const [showRaw, setShowRaw] = useState(false);
    const [search, setSearch] = useState('');
    const [action, setAction] = useState<ActionFilter>('all');
    const [protocol, setProtocol] = useState<ProtocolFilter>('all');

    const query = search.trim().toLowerCase();
    const matches = (...values: (string | number)[]) => values.join(' ').toLowerCase().includes(query);
    const rules = report.rules.map(parseRule);
    const exposed = report.listening.filter((socket) => !isLoopback(socket.address)).length;
    const ufw = report.kind === 'ufw';
    const zones = report.kind === 'firewalld' ? parseFirewalld(report.lines) : null;
    const ruleset = report.kind === 'iptables' ? parseIptables(report.lines) : null;
    const parsed = zones !== null || ruleset !== null;
    const raw = !ufw && (!parsed || showRaw);
    const ruleCount = ufw
        ? rules.length
        : (ruleset?.rules.length ??
          zones?.reduce(
              (sum, zone) =>
                  sum +
                  zone.services.length +
                  zone.ports.length +
                  zone.sourcePorts.length +
                  zone.protocols.length +
                  zone.forwardPorts.length +
                  zone.icmpBlocks.length +
                  zone.richRules.length,
              0,
          ));
    const protocolApplies = view === 'listening' || ufw || !raw;
    const filtered = search !== '' || action !== 'all' || (protocolApplies && protocol !== 'all');

    const clear = () => {
        setSearch('');
        setAction('all');
        setProtocol('all');
    };

    return (
        // The negative margin leaves room for focus rings inside the scroll box.
        <div className="@container -m-1 flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-1">
            {/* One row when there is room; otherwise search and filters drop to a second line. */}
            <div className="flex shrink-0 flex-wrap items-center gap-2 @3xl:flex-nowrap">
                <ViewSwitch
                    value={view}
                    ruleCount={ruleCount}
                    portCount={report.listening.length}
                    exposed={exposed}
                    onChange={(next) => {
                        setView(next);
                        setAction('all');
                    }}
                />
                <div
                    className={cn(
                        'order-last flex min-w-0 basis-full flex-wrap items-center gap-2 @3xl:order-none @3xl:flex-1 @3xl:basis-0 [&>label]:min-w-32 @3xl:[&>label]:basis-32',
                        // UFW has two filters, which fill a narrow line on their own.
                        view === 'rules' && ufw ? '[&>label]:basis-full' : '[&>label]:basis-32',
                    )}
                >
                    <ToolbarSearch
                        value={search}
                        onChange={setSearch}
                        placeholder={view === 'rules' ? 'Search rules…' : 'Search ports…'}
                        hint={false}
                    />
                    {filtered && (
                        <ToolbarButton icon={X} aria-label="Clear filters" title="Clear filters" onClick={clear} />
                    )}
                    {view === 'rules' && ufw && (
                        <FilterMenu title="Action" value={action} options={ACTION_OPTIONS} onChange={setAction} />
                    )}
                    {protocolApplies && (
                        <FilterMenu
                            title="Protocol"
                            value={protocol}
                            options={PROTOCOL_OPTIONS}
                            onChange={setProtocol}
                        />
                    )}
                </div>
                <div className="ml-auto flex items-center gap-2">
                    {view === 'rules' && parsed && (
                        <Button
                            type="button"
                            variant="outline"
                            size="icon-sm"
                            className={cn('size-8', showRaw && 'bg-muted dark:bg-muted')}
                            aria-label="Raw output"
                            aria-pressed={showRaw}
                            title={showRaw ? 'Show structured rules' : 'Show raw output'}
                            onClick={() => setShowRaw(!showRaw)}
                        >
                            <CodeXml />
                        </Button>
                    )}
                    <RefreshButton loading={loading} onClick={onReload} />
                </div>
            </div>

            {view === 'listening' ? (
                <ListeningTable
                    sockets={report.listening.filter(
                        (socket) =>
                            (protocol === 'all' || socket.protocol === protocol) &&
                            matches(socket.port, socket.protocol, socket.address),
                    )}
                    total={report.listening.length}
                />
            ) : report.kind === 'none' ? (
                <TableEmpty
                    icon={<ShieldOff className="size-8" strokeWidth={1.5} />}
                    title="No host firewall found"
                    hint="ufw, firewalld and iptables are all missing. Listening ports are reachable unless a cloud firewall blocks them."
                />
            ) : raw ? (
                <RawRules lines={report.lines.filter((line) => matches(line))} unrecognized={!parsed} />
            ) : zones ? (
                <FirewalldZones zones={zones} query={query} protocol={protocol} />
            ) : ruleset ? (
                <IptablesRules ruleset={ruleset} query={query} protocol={protocol} />
            ) : (
                <RulesTable
                    rules={rules.filter(
                        (rule) =>
                            (action === 'all' || rule.verb === action) &&
                            (protocol === 'all' || rule.protocol === 'any' || rule.protocol === protocol) &&
                            matches(rule.port, rule.protocol, rule.action, rule.source, rule.comment),
                    )}
                    total={rules.length}
                    active={report.active}
                />
            )}
        </div>
    );
}

function ViewSwitch({
    value,
    ruleCount,
    portCount,
    exposed,
    onChange,
}: {
    value: View;
    ruleCount?: number;
    portCount: number;
    exposed: number;
    onChange: (value: View) => void;
}) {
    const options: { id: View; label: ReactNode; count?: number; title?: string }[] = [
        { id: 'rules', label: 'Rules', count: ruleCount },
        {
            id: 'listening',
            label: (
                <>
                    Listening<span className="max-sm:sr-only"> ports</span>
                </>
            ),
            count: portCount,
            title: `${exposed} of ${portCount} reachable from the network`,
        },
    ];

    return (
        <SlidingGroup
            role="group"
            aria-label="View"
            activeKey={value}
            pillClassName="bg-muted"
            className="flex h-8 shrink-0 items-center rounded-lg border border-border bg-card p-0.5"
        >
            {options.map(({ id, label, count, title }) => (
                <button
                    key={id}
                    type="button"
                    title={title}
                    data-active={value === id}
                    aria-pressed={value === id}
                    onClick={() => onChange(id)}
                    className={cn(
                        'relative z-10 h-full cursor-pointer rounded-md px-2.5 text-xs font-medium whitespace-nowrap outline-none focus-visible:ring-2 focus-visible:ring-ring sm:px-3',
                        value === id ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
                    )}
                >
                    {label}
                    {count !== undefined && (
                        <span className="ml-1.5 font-normal text-muted-foreground tabular-nums"> {count}</span>
                    )}
                </button>
            ))}
        </SlidingGroup>
    );
}

function RulesTable({
    rules,
    total,
    active,
}: {
    rules: ReturnType<typeof parseRule>[];
    total: number;
    active: boolean;
}) {
    if (rules.length === 0) {
        return (
            <TableEmpty
                icon={<ShieldCheck className="size-8" strokeWidth={1.5} />}
                title={total > 0 ? 'No rules match' : active ? 'No allow rules' : 'UFW is installed but inactive'}
                hint={
                    total > 0
                        ? 'Try a different search or filter.'
                        : active
                          ? 'The default policy applies to every port.'
                          : 'Every listening port is reachable.'
                }
            />
        );
    }

    return (
        <DataTable
            storageKey="server-show-firewall-rules"
            className="min-h-64"
            head={
                <>
                    <Th first width={180}>
                        Port
                    </Th>
                    <Th width={110} icon={<ArrowRightLeft className="size-3.5" />}>
                        Protocol
                    </Th>
                    <Th width={150}>Action</Th>
                    <Th icon={<MapPin className="size-3.5" />}>Source</Th>
                    <Th icon={<MessageSquare className="size-3.5" />}>Comment</Th>
                </>
            }
        >
            {rules.map((rule, index) => {
                const style = rule.verb ? ACTIONS[rule.verb] : null;
                const ActionIcon = style?.icon ?? Shield;
                const SourceIcon = rule.source.startsWith('Anywhere') ? Globe : Network;

                return (
                    <Tr key={index}>
                        <Td first mono height={44}>
                            {rule.port}
                        </Td>
                        <Td mono muted height={44}>
                            {rule.protocol === 'any' ? 'Any' : rule.protocol.toUpperCase()}
                        </Td>
                        <Td height={44}>
                            <ActionIcon aria-hidden className={cn('size-3.5 shrink-0', style?.className)} />
                            <span className="truncate text-xs">{rule.action}</span>
                        </Td>
                        <Td mono muted height={44}>
                            <SourceIcon aria-hidden className="size-3.5 shrink-0" />
                            <span className="truncate">{rule.source}</span>
                        </Td>
                        <Td muted height={44}>
                            {rule.comment || '—'}
                        </Td>
                    </Tr>
                );
            })}
        </DataTable>
    );
}

function ListeningTable({ sockets, total }: { sockets: FirewallReport['listening']; total: number }) {
    if (sockets.length === 0) {
        return <TableEmpty title={total > 0 ? 'No ports match' : 'No listening sockets reported'} />;
    }

    return (
        <DataTable
            storageKey="server-show-listening"
            className="min-h-64"
            minWidth={0}
            head={
                <>
                    <Th
                        first
                        width={180}
                        className="max-sm:w-20! max-sm:min-w-0!"
                        icon={<Plug className="size-3.5 max-sm:hidden" />}
                    >
                        Port
                    </Th>
                    <Th
                        width={110}
                        className="max-sm:w-20! max-sm:min-w-0!"
                        icon={<ArrowRightLeft className="size-3.5 max-sm:hidden" />}
                    >
                        Protocol
                    </Th>
                    <Th icon={<MapPin className="size-3.5" />}>Address</Th>
                    <Th className="max-sm:w-13! max-sm:min-w-0!" icon={<Globe className="size-3.5" />}>
                        <span className="max-sm:sr-only">Exposure</span>
                    </Th>
                </>
            }
        >
            {sockets.map((socket) => {
                const local = isLoopback(socket.address);
                const ExposureIcon = local ? Lock : Globe;

                return (
                    <Tr key={`${socket.protocol}-${socket.address}-${socket.port}`}>
                        <Td first mono height={44}>
                            {socket.port}
                        </Td>
                        <Td mono muted height={44}>
                            {socket.protocol.toUpperCase()}
                        </Td>
                        <Td mono muted height={44}>
                            <span className="truncate" title={socket.address}>
                                {socket.address}
                            </span>
                        </Td>
                        <Td muted={local} height={44}>
                            <ExposureIcon aria-hidden className="size-3.5 shrink-0" />
                            <span className="truncate text-xs max-sm:sr-only">
                                {local ? 'This host only' : 'Network'}
                            </span>
                        </Td>
                    </Tr>
                );
            })}
        </DataTable>
    );
}
