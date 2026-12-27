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
    Plus,
    Power,
    RefreshCw,
    Shield,
    ShieldCheck,
    ShieldOff,
    Trash2,
    TriangleAlert,
    X,
} from 'lucide-react';
import { type ComponentProps, Fragment, useState } from 'react';
import { createPortal } from 'react-dom';
import { cn } from '../../../lib/utils';
import { FilterMenu, ToolbarButton, ToolbarSearch } from '../../ListKit';
import { allOption, dotOption } from '../../shared/OptionIcons';
import { Button } from '../../ui/button';
import { DataTable, RowAction, TableEmpty, Td, Th, Tr } from '../../ui/table';
import { useInspection } from '../ServerSections';
import { type FirewallChange, FirewallDialogs, Segments, useFirewallChanges } from './FirewallControls';
import { FirewallRuleSheet } from './FirewallRuleSheet';
import { FirewalldZones, IptablesRules, RawRules, type ZoneRule } from './FirewallRules';
import { parseFirewalld, parseIptables } from './firewallText';

interface FirewallReport {
    kind: 'ufw' | 'firewalld' | 'iptables' | 'none';
    active: boolean;
    rules: { to: string; action: string; from: string; fingerprint: string | null }[];
    lines: string[];
    zone_rules: ZoneRule[];
    listening: { protocol: 'tcp' | 'udp'; address: string; port: number }[];
    read_only_reason: string | null;
    default_incoming: 'allow' | 'deny' | null;
    ssh_ports: number[];
}

interface ServerFacts {
    serverId: number;
    serverName: string;
    sshPort: number;
    canAdminister: boolean;
    /** Where the page header takes this section's primary action. */
    headerSlot: HTMLElement | null;
}

const ACTIONS = {
    allow: { icon: Check, className: 'text-success' },
    deny: { icon: Ban, className: 'text-danger' },
    reject: { icon: Ban, className: 'text-danger' },
    limit: { icon: Gauge, className: 'text-warning' },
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
        fingerprint: rule.fingerprint,
    };
}

const isLoopback = (address: string) => address.startsWith('127.') || address === '::1';

function IconButton({
    label,
    spinning = false,
    className,
    ...props
}: Omit<ComponentProps<typeof ToolbarButton>, 'label'> & { label: string; spinning?: boolean }) {
    return (
        <ToolbarButton
            aria-label={label}
            title={label}
            {...props}
            className={cn(
                'size-8 justify-center p-0 hover:[&>svg]:text-foreground disabled:pointer-events-none disabled:opacity-50',
                spinning && '[&>svg]:animate-spin',
                className,
            )}
        />
    );
}

export function FirewallSection({ active, ...server }: ServerFacts & { active: boolean }) {
    const { serverId } = server;
    const { result, loading, reload } = useInspection<FirewallReport>(`/servers/${serverId}/firewall`, active, {
        cached: true,
    });

    if (result === null) {
        return (
            <TableEmpty
                className="appear-late flex-1"
                icon={<Loader2 className="size-8 animate-spin" strokeWidth={1.5} />}
                title="Asking the server…"
                hint="This can take a few seconds."
            />
        );
    }
    if (result.state === 'unavailable') {
        return (
            <div className="flex flex-col gap-4">
                <div className="flex items-center justify-between">
                    <p className="flex items-center gap-2 text-xs font-medium text-foreground">
                        <StatusDot on={false} />
                        Firewall unavailable
                    </p>
                    <IconButton
                        icon={RefreshCw}
                        label="Refresh"
                        spinning={loading}
                        disabled={loading}
                        onClick={reload}
                    />
                </div>
                <TableEmpty title="Firewall could not be read" hint={result.reason} />
            </div>
        );
    }

    return <FirewallView server={server} report={result.report} loading={loading} onReload={reload} />;
}

function FirewallView({
    server,
    report,
    loading,
    onReload,
}: {
    server: ServerFacts;
    report: FirewallReport;
    loading: boolean;
    onReload: () => void;
}) {
    const [view, setView] = useState<View>('rules');
    const [showRaw, setShowRaw] = useState(false);
    const [search, setSearch] = useState('');
    const [action, setAction] = useState<ActionFilter>('all');
    const [protocol, setProtocol] = useState<ProtocolFilter>('all');
    const [adding, setAdding] = useState(false);
    const [pending, setPending] = useState<FirewallChange | null>(null);
    const changes = useFirewallChanges(server.serverId, onReload);

    const managed = report.kind === 'ufw' || report.kind === 'firewalld' ? report.kind : null;
    const controls = server.canAdminister && managed !== null && report.read_only_reason === null;
    // ufw edits its rules while off; firewalld only while it runs.
    const canAdd = controls && (managed === 'ufw' || report.active);
    const onRemove = canAdd
        ? (fingerprint: string, label: string) => setPending({ kind: 'remove', fingerprint, label })
        : undefined;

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
            {managed && <StatusLine report={report} />}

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
                    {filtered && <IconButton icon={X} label="Clear filters" onClick={clear} />}
                </div>
                <div className="ml-auto flex items-center gap-2">
                    {view === 'rules' && parsed && (
                        <IconButton
                            icon={CodeXml}
                            label="Raw output"
                            title={showRaw ? 'Show structured rules' : 'Show raw output'}
                            aria-pressed={showRaw}
                            className={cn(showRaw && 'bg-muted hover:bg-muted [&>svg]:text-foreground')}
                            onClick={() => setShowRaw(!showRaw)}
                        />
                    )}
                    {controls && (
                        <IconButton
                            icon={changes.processing ? Loader2 : Power}
                            label={report.active ? 'Disable firewall' : 'Enable firewall'}
                            spinning={changes.processing}
                            disabled={changes.processing}
                            onClick={() => setPending({ kind: 'toggle', enabled: !report.active })}
                        />
                    )}
                    <IconButton
                        icon={RefreshCw}
                        label="Refresh"
                        spinning={loading}
                        disabled={loading}
                        onClick={onReload}
                    />
                </div>
            </div>

            {canAdd &&
                server.headerSlot &&
                createPortal(
                    <Button
                        type="button"
                        className="h-9 gap-1.5 px-3.5 text-xs font-semibold"
                        disabled={changes.processing}
                        onClick={() => setAdding(true)}
                    >
                        <Plus className="size-3.5" />
                        New rule
                    </Button>,
                    server.headerSlot,
                )}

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
                <FirewalldZones
                    zones={zones}
                    query={query}
                    protocol={protocol}
                    removable={report.zone_rules}
                    onRemove={onRemove}
                />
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
                    onRemove={onRemove}
                />
            )}
            {managed && (
                <>
                    <FirewallRuleSheet
                        open={adding}
                        onClose={() => setAdding(false)}
                        kind={managed}
                        sshPort={report.ssh_ports[0] ?? server.sshPort}
                        changes={changes}
                    />
                    <FirewallDialogs
                        serverName={server.serverName}
                        kind={managed}
                        pending={pending}
                        onClose={() => setPending(null)}
                        changes={changes}
                    />
                </>
            )}
        </div>
    );
}

function StatusDot({ on }: { on: boolean }) {
    return (
        <span
            aria-hidden
            className={cn('size-1.5 shrink-0 rounded-full', on ? 'bg-success-solid' : 'bg-muted-foreground/40')}
        />
    );
}

/** Whether the firewall is on, and what it does not cover. */
function StatusLine({ report }: { report: FirewallReport }) {
    const notes = [
        report.active &&
            report.default_incoming &&
            `Unlisted connections are ${report.default_incoming === 'allow' ? 'allowed' : 'blocked'}`,
        report.read_only_reason,
    ].filter(Boolean);

    return (
        <div className="flex shrink-0 flex-col gap-1.5 text-xs/5 text-muted-foreground">
            <p className="flex items-baseline gap-2">
                <span className="flex h-3 items-center">
                    <StatusDot on={report.active} />
                </span>
                <span className="min-w-0">
                    <span className="font-medium text-foreground">
                        {report.kind} {report.active ? 'active' : 'inactive'}
                    </span>
                    {notes.map((note) => (
                        <Fragment key={String(note)}>
                            <span aria-hidden className="mx-1.5 text-muted-foreground/60">
                                ·
                            </span>
                            {note}
                        </Fragment>
                    ))}
                </span>
            </p>
            {report.kind === 'ufw' && (
                <p className="flex items-start gap-2">
                    <TriangleAlert aria-hidden className="mt-1 -mr-0.5 -ml-[3px] size-3 shrink-0 text-warning" />
                    Published Docker ports bypass ufw, so a deny rule does not close them.
                </p>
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
    const count = (total?: number) =>
        total !== undefined && <span className="font-normal text-muted-foreground tabular-nums">{total}</span>;

    return (
        <Segments
            label="View"
            value={value}
            onChange={onChange}
            className="h-8"
            buttonClassName="px-2.5 sm:px-3"
            options={[
                {
                    value: 'rules',
                    label: (
                        <>
                            <span>Rules</span> {count(ruleCount)}
                        </>
                    ),
                },
                {
                    value: 'listening',
                    title: `${exposed} of ${portCount} reachable from the network`,
                    label: (
                        <>
                            <span>
                                Listening<span className="max-sm:sr-only"> ports</span>
                            </span>{' '}
                            {count(portCount)}
                        </>
                    ),
                },
            ]}
        />
    );
}

function RulesTable({
    rules,
    total,
    active,
    onRemove,
}: {
    rules: ReturnType<typeof parseRule>[];
    total: number;
    active: boolean;
    onRemove?: (fingerprint: string, label: string) => void;
}) {
    if (rules.length === 0) {
        return (
            <TableEmpty
                icon={<ShieldCheck className="size-8" strokeWidth={1.5} />}
                title={total > 0 ? 'No rules match' : active ? 'No rules' : 'UFW is installed but inactive'}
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
                    {onRemove && <Th width={64}>Actions</Th>}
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
                        {onRemove && (
                            <Td height={44}>
                                {rule.fingerprint && (
                                    <RowAction
                                        danger
                                        label={`Delete ${rule.action.toLowerCase()} ${rule.port}`}
                                        onClick={() =>
                                            onRemove(
                                                rule.fingerprint!,
                                                `${rule.action.toLowerCase()} ${rule.port} from ${rule.source}`,
                                            )
                                        }
                                    >
                                        <Trash2 className="size-3.5" />
                                    </RowAction>
                                )}
                            </Td>
                        )}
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
                        <Td muted height={44}>
                            <ExposureIcon
                                aria-hidden
                                className={cn('size-3.5 shrink-0', !local && 'text-foreground')}
                            />
                            <span className={cn('truncate max-sm:sr-only', !local && 'text-foreground/90')}>
                                {local ? 'This host only' : 'Network'}
                            </span>
                        </Td>
                    </Tr>
                );
            })}
        </DataTable>
    );
}
