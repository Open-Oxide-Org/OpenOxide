import {
    ArrowRightLeft,
    Box,
    CodeXml,
    Copy,
    Cpu,
    Globe,
    Loader2,
    Lock,
    MapPin,
    MessageSquare,
    Network,
    Plus,
    Power,
    RefreshCw,
    Shield,
    ShieldCheck,
    ShieldOff,
    Trash2,
    X,
} from 'lucide-react';
import { Link } from '@inertiajs/react';
import { type ComponentProps, useState } from 'react';
import { createPortal } from 'react-dom';
import { copyText } from '../../../lib/clipboard';
import { cn } from '../../../lib/utils';
import { FilterMenu, ToolbarButton, ToolbarSearch } from '../../ListKit';
import { allOption, dotOption } from '../../shared/OptionIcons';
import { Button } from '../../ui/button';
import { DotLabel, type DotTone } from '../../ui/dot-label';
import { DataTable, RowAction, TableEmpty, Td, Th, Tr } from '../../ui/table';
import { useInspection } from '../ServerSections';
import { type FirewallChange, FirewallDialogs, useFirewallChanges } from './FirewallControls';
import { FirewallRuleSheet } from './FirewallRuleSheet';
import {
    FirewalldZones,
    IptablesRules,
    PROTECTED_HINT,
    PROTOCOL_TONE,
    ProtectedMark,
    ProtocolLabel,
    RawRules,
    type ZoneRule,
} from './FirewallRules';
import { parseFirewalld, parseIptables } from './firewallText';
import { TablePane, TablePanes } from './TablePane';

interface ListeningSocket {
    protocol: 'tcp' | 'udp';
    address: string;
    port: number;
    /** Sent to administrators only, and only when the host names the process. */
    process: string | null;
    pid: number | null;
    user: string | null;
    container: { name: string | null; service: { id: number; name: string } | null } | null;
}

interface FirewallReport {
    kind: 'ufw' | 'firewalld' | 'iptables' | 'none';
    active: boolean;
    rules: { to: string; action: string; from: string; fingerprint: string | null; protected?: boolean }[];
    lines: string[];
    zone_rules: ZoneRule[];
    listening: ListeningSocket[];
    read_only_reason: string | null;
    default_incoming: 'allow' | 'deny' | null;
    ssh_ports: number[];
}

interface ServerFacts {
    serverId: number;
    serverName: string;
    canAdminister: boolean;
    /** Where the page header takes this section's primary action. */
    headerSlot: HTMLElement | null;
    /** Opens another section of the server page, such as `docker/containers`. */
    onSelectSection: (hash: string) => void;
}

const ACTIONS = {
    allow: 'success',
    deny: 'danger',
    reject: 'danger',
    limit: 'warning',
} as const satisfies Record<string, DotTone>;

type Action = keyof typeof ACTIONS;
type ActionFilter = 'all' | Action;
type ProtocolFilter = 'all' | 'tcp' | 'udp';

const ACTION_OPTIONS = [
    allOption<ActionFilter>('all', 'Any action', Shield),
    { ...dotOption('allow', 'Allow', ACTIONS.allow), value: 'allow' as const },
    { ...dotOption('deny', 'Deny', ACTIONS.deny), value: 'deny' as const },
    { ...dotOption('reject', 'Reject', ACTIONS.reject), value: 'reject' as const },
    { ...dotOption('limit', 'Limit', ACTIONS.limit), value: 'limit' as const },
];

const PROTOCOL_OPTIONS = [
    allOption<ProtocolFilter>('all', 'Any protocol', ArrowRightLeft),
    { ...dotOption('tcp', 'TCP', PROTOCOL_TONE.tcp), value: 'tcp' as const },
    { ...dotOption('udp', 'UDP', PROTOCOL_TONE.udp), value: 'udp' as const },
];

/** Why a protected port is open, for a rule added without a comment. */
function protectedPurpose(port: string, protocol: 'tcp' | 'udp' | 'any', sshPorts: number[]) {
    if (!/^\d+$/.test(port)) return '';
    if (protocol === 'any') return sshPorts.includes(Number(port)) ? 'SSH' : '';
    if (port === '7946') return 'Docker Swarm discovery';
    if (protocol === 'tcp') return port === '2377' ? 'Docker Swarm management' : 'SSH';
    return port === '4789' ? 'Docker Swarm overlay (VXLAN)' : 'OpenOxide agent (iroh UDP)';
}

/** Splits ufw's `80,443/tcp (v6)` target, and the `# note` it appends to the source. */
function parseRule(rule: FirewallReport['rules'][number], sshPorts: number[]) {
    const target = /^([\d,:]+)(?:\/(tcp|udp))?(?=\s|$)(.*)$/.exec(rule.to);
    const [from, ...comment] = rule.from.split('# ');
    const verb = rule.action.split(' ')[0].toLowerCase();
    const port = target ? `${target[1]}${target[3]}` : rule.to;
    const protocol = (target?.[2] ?? 'any') as 'tcp' | 'udp' | 'any';
    const fallback = rule.protected ? protectedPurpose(target?.[1] ?? '', protocol, sshPorts) : '';

    return {
        port,
        protocol,
        verb: verb in ACTIONS ? (verb as Action) : null,
        action: rule.action,
        source: from.trim(),
        comment: comment.join('# ').trim() || fallback,
        fingerprint: rule.fingerprint,
        protected: rule.protected ?? false,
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
            <TableEmpty
                title="Firewall could not be read"
                hint={result.reason}
                action={
                    <IconButton
                        icon={RefreshCw}
                        label="Refresh"
                        spinning={loading}
                        disabled={loading}
                        onClick={reload}
                    />
                }
            />
        );
    }

    return (
        <FirewallView
            // A hidden tab stays mounted and must leave the shared page header alone.
            server={active ? server : { ...server, headerSlot: null }}
            report={result.report}
            loading={loading}
            onReload={reload}
        />
    );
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
    const [showRaw, setShowRaw] = useState(false);
    const [search, setSearch] = useState('');
    const [action, setAction] = useState<ActionFilter>('all');
    const [protocol, setProtocol] = useState<ProtocolFilter>('all');
    const [portSearch, setPortSearch] = useState('');
    const [portProtocol, setPortProtocol] = useState<ProtocolFilter>('all');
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
    const rules = report.rules.map((rule) => parseRule(rule, report.ssh_ports));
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
    const protocolApplies = ufw || !raw;
    const filtered = search !== '' || action !== 'all' || (protocolApplies && protocol !== 'all');

    const clear = () => {
        setSearch('');
        setAction('all');
        setProtocol('all');
    };
    const portsFiltered = portSearch !== '' || portProtocol !== 'all';
    const portQuery = portSearch.trim().toLowerCase();
    const sockets = report.listening.filter(
        (socket) =>
            (portProtocol === 'all' || socket.protocol === portProtocol) &&
            [
                socket.port,
                socket.protocol,
                socket.address,
                socket.process ?? '',
                socket.pid ?? '',
                socket.user ?? '',
                socket.container?.name ?? '',
                socket.container?.service?.name ?? '',
            ]
                .join(' ')
                .toLowerCase()
                .includes(portQuery),
    );

    return (
        // The negative margin leaves room for focus rings inside the scroll box.
        <div className="@container -m-1 flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-1">
            {controls &&
                server.headerSlot &&
                createPortal(
                    <>
                        <Button
                            type="button"
                            variant="outline"
                            size="icon"
                            aria-label={report.active ? 'Disable firewall' : 'Enable firewall'}
                            title={report.active ? 'Disable firewall' : 'Enable firewall'}
                            disabled={changes.processing}
                            onClick={() => setPending({ kind: 'toggle', enabled: !report.active })}
                        >
                            {changes.processing ? (
                                <Loader2 className="size-4 animate-spin" />
                            ) : (
                                <Power className="size-4" />
                            )}
                        </Button>
                        {canAdd && (
                            <Button
                                type="button"
                                className="h-9 gap-1.5 px-3.5 text-xs font-semibold"
                                disabled={changes.processing}
                                onClick={() => setAdding(true)}
                            >
                                <Plus className="size-3.5" />
                                New rule
                            </Button>
                        )}
                    </>,
                    server.headerSlot,
                )}

            <TablePanes>
                <TablePane
                    title="Rules"
                    count={ruleCount}
                    status={
                        report.kind === 'none'
                            ? undefined
                            : {
                                  tone: report.active ? 'ok' : 'idle',
                                  label: `${report.kind} ${report.active ? 'active' : 'inactive'}`,
                                  hint: report.read_only_reason ?? undefined,
                              }
                    }
                    actions={
                        <>
                            {parsed && (
                                <IconButton
                                    icon={CodeXml}
                                    label="Raw output"
                                    title={showRaw ? 'Show structured rules' : 'Show raw output'}
                                    aria-pressed={showRaw}
                                    className={cn(showRaw && 'bg-muted hover:bg-muted [&>svg]:text-foreground')}
                                    onClick={() => setShowRaw(!showRaw)}
                                />
                            )}
                            <IconButton
                                icon={RefreshCw}
                                label="Refresh"
                                spinning={loading}
                                disabled={loading}
                                onClick={onReload}
                            />
                        </>
                    }
                    toolbar={
                        <>
                            <ToolbarSearch
                                value={search}
                                onChange={setSearch}
                                placeholder="Search rules…"
                                hint={false}
                            />
                            {ufw && (
                                <FilterMenu
                                    title="Action"
                                    value={action}
                                    options={ACTION_OPTIONS}
                                    onChange={setAction}
                                />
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
                        </>
                    }
                >
                    {report.kind === 'none' ? (
                        <TableEmpty
                            icon={<ShieldOff className="size-8" strokeWidth={1.5} />}
                            title="No host firewall found"
                            hint="ufw, firewalld and iptables are all missing. Listening ports are reachable unless a cloud firewall blocks them."
                        />
                    ) : raw ? (
                        <div className="flex min-h-0 flex-1 flex-col overflow-auto p-3">
                            <RawRules lines={report.lines.filter((line) => matches(line))} unrecognized={!parsed} />
                        </div>
                    ) : zones ? (
                        <div className="min-h-0 flex-1 overflow-auto p-3">
                            <FirewalldZones
                                zones={zones}
                                query={query}
                                protocol={protocol}
                                removable={report.zone_rules}
                                onRemove={onRemove}
                            />
                        </div>
                    ) : ruleset ? (
                        <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-auto p-3">
                            <IptablesRules ruleset={ruleset} query={query} protocol={protocol} />
                        </div>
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
                </TablePane>
                <TablePane
                    title="Listening ports"
                    count={report.listening.length}
                    countHint={`${exposed} of ${report.listening.length} reachable from the network`}
                    toolbar={
                        <>
                            <ToolbarSearch
                                value={portSearch}
                                onChange={setPortSearch}
                                placeholder="Search ports…"
                                shortcut={false}
                            />
                            <FilterMenu
                                title="Protocol"
                                value={portProtocol}
                                options={PROTOCOL_OPTIONS}
                                onChange={setPortProtocol}
                            />
                            {portsFiltered && (
                                <IconButton
                                    icon={X}
                                    label="Clear port filters"
                                    onClick={() => {
                                        setPortSearch('');
                                        setPortProtocol('all');
                                    }}
                                />
                            )}
                        </>
                    }
                >
                    <ListeningTable
                        sockets={sockets}
                        total={report.listening.length}
                        canAdminister={server.canAdminister}
                        onSelectSection={server.onSelectSection}
                    />
                </TablePane>
            </TablePanes>
            {managed && (
                <>
                    <FirewallRuleSheet
                        open={adding}
                        onClose={() => setAdding(false)}
                        kind={managed}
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
            storageKey="server-show-firewall-rules-split"
            minWidth={0}
            head={
                <>
                    <Th first width={100} className="@max-md:w-20! @max-md:min-w-0!">
                        Port
                    </Th>
                    <Th width={100} className="@max-md:hidden">
                        Protocol
                    </Th>
                    <Th width={110} className="@max-md:w-24! @max-md:min-w-0!">
                        Action
                    </Th>
                    <Th icon={<MapPin className="size-3.5" />}>Source</Th>
                    <Th icon={<MessageSquare className="size-3.5" />} className="@max-2xl:hidden">
                        Comment
                    </Th>
                    {onRemove && (
                        <Th width={64} className="@max-md:w-13! @max-md:min-w-0!">
                            Actions
                        </Th>
                    )}
                </>
            }
        >
            {rules.map((rule, index) => {
                const SourceIcon = rule.source.startsWith('Anywhere') ? Globe : Network;

                return (
                    <Tr key={index}>
                        <Td first mono height={44}>
                            {rule.port}
                            {rule.protocol !== 'any' && (
                                <span className="text-muted-foreground @md:hidden">/{rule.protocol}</span>
                            )}
                            {rule.protected && <ProtectedMark />}
                        </Td>
                        <Td mono muted height={44} className="@max-md:hidden">
                            {rule.protocol === 'any' ? 'Any' : <ProtocolLabel protocol={rule.protocol} />}
                        </Td>
                        <Td height={44}>
                            <DotLabel tone={rule.verb ? ACTIONS[rule.verb] : 'muted'} className="text-xs">
                                {rule.action}
                            </DotLabel>
                        </Td>
                        <Td mono muted height={44}>
                            <SourceIcon aria-hidden className="size-3.5 shrink-0" />
                            <span className="truncate">{rule.source}</span>
                        </Td>
                        <Td muted height={44} className="@max-2xl:hidden">
                            {rule.comment || '—'}
                        </Td>
                        {onRemove && (
                            <Td height={44}>
                                {rule.fingerprint && (
                                    <RowAction
                                        danger
                                        disabled={rule.protected}
                                        title={rule.protected ? PROTECTED_HINT : undefined}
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

/** The line the copy action puts on the clipboard. */
function describeSocket({ protocol, address, port, process, pid, user, container }: ListeningSocket) {
    return [
        `${address.includes(':') ? `[${address}]` : address}:${port}/${protocol}`,
        process && `${process}${pid === null ? '' : ` (PID ${pid})`}`,
        user && `user ${user}`,
        container?.name && `container ${container.name}`,
        container?.service && `service ${container.service.name}`,
    ]
        .filter(Boolean)
        .join(' · ');
}

/** The service or container behind a port, and otherwise the process holding it. */
function PortOwner({
    socket,
    canAdminister,
    onSelectSection,
}: {
    socket: ListeningSocket;
    canAdminister: boolean;
    onSelectSection: (hash: string) => void;
}) {
    const { container, process, pid, user } = socket;
    const holder = process && `${process}${pid === null ? '' : ` · PID ${pid}`}${user ? ` · ${user}` : ''}`;

    if (container) {
        const { service, name } = container;

        const title = [name, holder].filter(Boolean).join(' · ');
        const className = 'truncate text-foreground/90 hover:underline';

        return (
            <>
                <Box aria-hidden className="size-3.5 shrink-0" />
                {service ? (
                    <Link href={`/services/${service.id}`} className={className} title={title}>
                        {service.name}
                    </Link>
                ) : (
                    <button
                        type="button"
                        className={className}
                        title={title}
                        onClick={() => onSelectSection('docker/containers')}
                    >
                        {name}
                    </button>
                )}
            </>
        );
    }
    if (holder) {
        return (
            <>
                <Cpu aria-hidden className="size-3.5 shrink-0" />
                <span className="truncate" title={holder}>
                    {holder}
                </span>
            </>
        );
    }

    return canAdminister ? (
        <span className="truncate" title="The host names another user's processes only to root.">
            Owner unavailable
        </span>
    ) : (
        <span title="Only administrators see processes.">—</span>
    );
}

function ListeningTable({
    sockets,
    total,
    canAdminister,
    onSelectSection,
}: {
    sockets: ListeningSocket[];
    total: number;
    canAdminister: boolean;
    onSelectSection: (hash: string) => void;
}) {
    if (sockets.length === 0) {
        return <TableEmpty title={total > 0 ? 'No ports match' : 'No listening sockets reported'} />;
    }

    return (
        <DataTable
            storageKey="server-show-listening-split"
            minWidth={480}
            head={
                <>
                    <Th first width={96} className="@max-md:w-24! @max-md:min-w-0!">
                        Port
                    </Th>
                    <Th width={96} className="@max-lg:hidden">
                        Protocol
                    </Th>
                    <Th icon={<MapPin className="size-3.5 @max-md:hidden" />}>Address</Th>
                    <Th width={120} className="@max-2xl:w-13! @max-2xl:min-w-0!" icon={<Globe className="size-3.5" />}>
                        <span className="@max-2xl:sr-only">Exposure</span>
                    </Th>
                    <Th icon={<Cpu className="size-3.5 @max-md:hidden" />}>Owner</Th>
                    <Th width={64} className="@max-md:w-13! @max-md:min-w-0!">
                        Actions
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
                            <span className="text-muted-foreground @lg:hidden">/{socket.protocol}</span>
                        </Td>
                        <Td mono muted height={44} className="@max-lg:hidden">
                            <ProtocolLabel protocol={socket.protocol} />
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
                            <span className={cn('truncate @max-2xl:sr-only', !local && 'text-foreground/90')}>
                                {local ? 'This host only' : 'Network'}
                            </span>
                        </Td>
                        <Td muted height={44}>
                            <PortOwner
                                socket={socket}
                                canAdminister={canAdminister}
                                onSelectSection={onSelectSection}
                            />
                        </Td>
                        <Td height={44}>
                            <RowAction
                                label={`Copy port ${socket.port} details`}
                                onClick={() => void copyText(describeSocket(socket))}
                            >
                                <Copy className="size-3.5" />
                            </RowAction>
                        </Td>
                    </Tr>
                );
            })}
        </DataTable>
    );
}
