import {
    ArrowRightLeft,
    Ban,
    Check,
    Copy,
    FolderOpen,
    Globe,
    Lock,
    type LucideIcon,
    MapPin,
    MessageSquare,
    Network,
    Plug,
    ScrollText,
    Shield,
    ShieldCheck,
    Terminal,
    Trash2,
    TriangleAlert,
} from 'lucide-react';
import { useEffect, useState } from 'react';
import { copyText } from '../../../lib/clipboard';
import { cn } from '../../../lib/utils';
import { Button } from '../../ui/button';
import { DotLabel, type DotTone } from '../../ui/dot-label';
import { Chip, DataTable, RowAction, TableEmpty, Td, Th, Tr } from '../../ui/table';
import type { FirewalldPort, FirewalldZone, IptablesRuleset } from './firewallText';

type ProtocolFilter = 'all' | 'tcp' | 'udp';

export const PROTOCOL_TONE: Record<Exclude<ProtocolFilter, 'all'>, DotTone> = { tcp: 'info', udp: 'muted' };

/** A protocol cell, dotted like its filter option. */
export function ProtocolLabel({ protocol }: { protocol: string }) {
    const tone = PROTOCOL_TONE[protocol as keyof typeof PROTOCOL_TONE];
    const label = protocol.toUpperCase();
    return tone ? <DotLabel tone={tone}>{label}</DotLabel> : <>{label || 'Any'}</>;
}

/** A line of a zone the panel can delete. */
export interface ZoneRule {
    zone: string;
    kind: 'port' | 'service' | 'rich';
    value: string;
    fingerprint: string;
    protected?: boolean;
}

export const PROTECTED_HINT = 'Protected: SSH / OpenOxide UDP / Docker Swarm. It cannot be removed or blocked.';

export function ProtectedMark() {
    return (
        <span title={PROTECTED_HINT} className="inline-flex shrink-0 items-center gap-1 text-muted-foreground">
            <Lock aria-hidden className="size-3" />
            <span className="text-[11px] @max-md:sr-only">Protected</span>
        </span>
    );
}

type Remove = (fingerprint: string, label: string) => void;

interface ServiceHint {
    ports: string;
    about: string;
    icon?: LucideIcon;
}

const SERVICES: Record<string, ServiceHint> = {
    ssh: { ports: '22/tcp', about: 'Remote shell', icon: Terminal },
    http: { ports: '80/tcp', about: 'Web traffic', icon: Globe },
    https: { ports: '443/tcp', about: 'Encrypted web traffic', icon: Lock },
    http3: { ports: '443/udp', about: 'HTTP over QUIC', icon: Lock },
    dns: { ports: '53/tcp, 53/udp', about: 'Name server', icon: Network },
    mdns: { ports: '5353/udp', about: 'Local name discovery', icon: Network },
    dhcp: { ports: '67/udp', about: 'Address server', icon: Network },
    'dhcpv6-client': { ports: '546/udp', about: 'IPv6 address lease', icon: Network },
    samba: { ports: '139/tcp, 445/tcp, 137-138/udp', about: 'Windows file sharing', icon: FolderOpen },
    'samba-client': { ports: '137-138/udp', about: 'Windows share browsing', icon: FolderOpen },
    nfs: { ports: '2049/tcp', about: 'Network file system', icon: FolderOpen },
    ftp: { ports: '21/tcp', about: 'File transfer', icon: FolderOpen },
    cockpit: { ports: '9090/tcp', about: 'Web console', icon: Globe },
    smtp: { ports: '25/tcp', about: 'Mail delivery' },
    ntp: { ports: '123/udp', about: 'Time sync' },
    postgresql: { ports: '5432/tcp', about: 'PostgreSQL database' },
    mysql: { ports: '3306/tcp', about: 'MySQL database' },
    redis: { ports: '6379/tcp', about: 'Redis' },
    wireguard: { ports: '51820/udp', about: 'VPN tunnel', icon: Lock },
    kdeconnect: { ports: '1714-1764/tcp, 1714-1764/udp', about: 'Device pairing' },
    'ipp-client': { ports: '631/udp', about: 'Printer discovery' },
};

const WIDE_RANGE = 1000;

const rangeSize = (port: string) => {
    const [from, to] = port.split('-').map(Number);
    return to === undefined ? 1 : to - from + 1;
};

const knownPort = ({ port, protocol }: FirewalldPort) =>
    Object.values(SERVICES).find((service) => service.ports === `${port}/${protocol}`)?.about;

const CARD = 'rounded-xl border border-border/70 bg-card/40';

const factLabel = (key: string) => key.replaceAll('-', ' ').replace('icmp', 'ICMP');

function Facts({ facts, className }: { facts: { key: string; value: string }[]; className?: string }) {
    return (
        <dl
            className={cn(
                'grid grid-cols-2 gap-x-4 gap-y-1.5 text-xs text-muted-foreground sm:flex sm:flex-wrap sm:gap-x-6',
                className,
            )}
        >
            {facts.map((fact) => (
                <div key={fact.key} className="flex min-w-0 items-baseline justify-between gap-1.5 sm:justify-start">
                    <dt className="min-w-0 first-letter:uppercase">{factLabel(fact.key)}</dt>
                    <dd className="font-mono text-[11.5px] break-words text-foreground/80 tabular-nums">
                        {fact.value}
                    </dd>
                </div>
            ))}
        </dl>
    );
}

/** What a zone applies to. */
function Attached({ icon: Icon, label, values }: { icon: LucideIcon; label: string; values: string[] }) {
    if (values.length === 0) return null;

    return (
        <p title={label} className="flex min-w-0 items-start gap-1.5 text-xs/5 text-muted-foreground">
            <Icon aria-hidden className="mt-[3px] size-3.5 shrink-0" />
            <span className="sr-only">{label}</span>
            <span className="flex min-w-0 flex-wrap gap-x-2.5 font-mono text-[11.5px]/5">
                {values.map((value) => (
                    <span key={value} className="break-all">
                        {value}
                    </span>
                ))}
            </span>
        </p>
    );
}

export function FirewalldZones({
    zones,
    query,
    protocol,
    removable,
    onRemove,
}: {
    zones: FirewalldZone[];
    query: string;
    protocol: ProtocolFilter;
    removable: ZoneRule[];
    onRemove?: Remove;
}) {
    return (
        <div className="flex shrink-0 flex-col gap-8 pt-2">
            {zones.map((zone) => (
                <Zone
                    key={zone.name}
                    zone={zone}
                    query={query}
                    protocol={protocol}
                    removable={removable.filter((rule) => rule.zone === zone.name)}
                    onRemove={onRemove}
                />
            ))}
        </div>
    );
}

/** One line of a zone, whichever kind of firewalld entry it came from. */
interface ZoneRow {
    icon: LucideIcon;
    /** The service's own name, or what kind of entry this is. */
    name: string;
    service?: boolean;
    value: string;
    /** Absent when `value` is a whole rule that needs the full width. */
    details?: string;
    wide?: boolean;
    /** Set for the entries a delete can name. */
    kind?: ZoneRule['kind'];
}

function portRow(kind: string, entry: FirewalldPort): ZoneRow {
    const size = rangeSize(entry.port);

    return {
        icon: Plug,
        kind: kind === 'Port' ? 'port' : undefined,
        name: size > 1 ? `${kind} range` : kind,
        value: `${entry.port}/${entry.protocol}`,
        details: size > 1 ? `${size.toLocaleString('en-US')} ports` : (knownPort(entry) ?? 'Single port'),
        wide: size >= WIDE_RANGE,
    };
}

function zoneRows(zone: FirewalldZone, query: string, protocol: ProtocolFilter): ZoneRow[] {
    const speaks = (ports: string) => protocol === 'all' || ports.includes(`/${protocol}`);
    const lines = (name: string, icon: LucideIcon, values: string[]) =>
        values.map((value): ZoneRow => ({ icon, name, value, kind: name === 'Rich rule' ? 'rich' : undefined }));

    const services = zone.services.map((name): ZoneRow => {
        const hint = SERVICES[name];
        return {
            icon: hint?.icon ?? Shield,
            name,
            service: true,
            kind: 'service',
            value: hint?.ports ?? '—',
            details: hint?.about ?? 'Defined by firewalld',
        };
    });
    const ports = [
        ...zone.ports.map((entry) => portRow('Port', entry)),
        ...zone.sourcePorts.map((entry) => portRow('Source port', entry)),
    ];

    return [
        ...services.filter((row) => row.value === '—' || speaks(row.value)),
        ...ports.filter((row) => speaks(row.value)),
        ...lines('Rich rule', ScrollText, zone.richRules),
        ...lines('Forward port', ArrowRightLeft, zone.forwardPorts),
        ...lines('Protocol', Network, zone.protocols),
        ...lines('ICMP block', Ban, zone.icmpBlocks),
    ].filter((row) => [row.name, row.value, row.details].join(' ').toLowerCase().includes(query));
}

function Zone({
    zone,
    query,
    protocol,
    removable,
    onRemove,
}: {
    zone: FirewalldZone;
    query: string;
    protocol: ProtocolFilter;
    removable: ZoneRule[];
    onRemove?: Remove;
}) {
    const rows = zoneRows(zone, query, protocol);
    const filtered = query !== '' || protocol !== 'all';
    const acceptsRest = zone.options.some(({ key, value }) => key === 'target' && value === 'ACCEPT');

    return (
        <article className="flex shrink-0 flex-col gap-3" data-zone={zone.name}>
            <header className="flex flex-wrap items-center gap-x-4 gap-y-1">
                <div className="flex min-w-0 items-center gap-2">
                    <h3 className="min-w-0 truncate text-sm font-medium text-foreground">{zone.name}</h3>
                    {zone.flags.map((flag) => (
                        <Chip key={flag}>{flag}</Chip>
                    ))}
                </div>
                <Attached icon={Network} label="Interfaces" values={zone.interfaces} />
                <Attached icon={MapPin} label="Sources" values={zone.sources} />
            </header>

            {/* A plain block keeps the table at its content height, so zones stack instead of sharing the space.
                Narrow screens hide the third column, which leaves the second one against the frame. */}
            <div className="max-sm:[&_:is(td,th):nth-child(2)]:border-r-0">
                <DataTable
                    storageKey="server-show-firewalld"
                    minWidth={0}
                    head={
                        rows.length > 0 && (
                            <>
                                <Th first width={260} className="max-sm:w-auto!" icon={<Shield className="size-3.5" />}>
                                    Rule
                                </Th>
                                <Th
                                    width={280}
                                    className="max-sm:w-34! max-sm:min-w-0!"
                                    icon={<Plug className="size-3.5" />}
                                >
                                    Port
                                </Th>
                                <Th className="max-sm:hidden" icon={<MessageSquare className="size-3.5" />}>
                                    Details
                                </Th>
                                {onRemove && (
                                    <Th width={64} className="max-sm:w-13! max-sm:min-w-0!">
                                        Actions
                                    </Th>
                                )}
                            </>
                        )
                    }
                    footer={
                        zone.options.length > 0 && (
                            <Facts
                                facts={zone.options}
                                className={cn(
                                    'bg-foreground/[0.015] px-5 py-3',
                                    rows.length === 0 && 'border-t-[0.5px] border-(--table-edge)',
                                )}
                            />
                        )
                    }
                >
                    {rows.map((row, index) => (
                        <ZoneTableRow
                            key={index}
                            row={row}
                            rule={removable.find(
                                (rule) =>
                                    rule.kind === row.kind &&
                                    rule.value === (row.kind === 'service' ? row.name : row.value),
                            )}
                            onRemove={onRemove}
                        />
                    ))}
                    {rows.length === 0 && (
                        <tr>
                            <td className="px-5 py-4 text-[13px]/5 text-muted-foreground">
                                {filtered ? (
                                    'Nothing in this zone matches.'
                                ) : (
                                    <>
                                        Nothing is explicitly allowed in this zone.
                                        {acceptsRest && ' Its ACCEPT target lets every connection in.'}
                                    </>
                                )}
                            </td>
                        </tr>
                    )}
                </DataTable>
            </div>
        </article>
    );
}

function ZoneTableRow({ row, rule, onRemove }: { row: ZoneRow; rule?: ZoneRule; onRemove?: Remove }) {
    const warning = row.wide && <TriangleAlert aria-label="Wide range" className="size-3.5 shrink-0 text-warning" />;

    return (
        <Tr>
            <Td first height={44}>
                <row.icon aria-hidden className="size-3.5 shrink-0 text-muted-foreground max-sm:hidden" />
                <div className="min-w-0">
                    <p
                        className={cn(
                            'truncate max-sm:whitespace-normal max-sm:[overflow-wrap:anywhere]',
                            row.service && 'font-mono text-xs',
                        )}
                        title={row.name}
                    >
                        {row.name}
                    </p>
                    {rule?.protected && <ProtectedMark />}
                    {row.details && (
                        <p className="flex items-center gap-1 text-[11px]/4 whitespace-normal text-muted-foreground sm:hidden">
                            {warning}
                            {row.details}
                        </p>
                    )}
                </div>
            </Td>
            {row.details === undefined ? (
                <td
                    colSpan={2}
                    className="border-b-[0.5px] border-(--table-edge-cell) py-3 pr-5 pl-3 font-mono text-xs/5 text-foreground/90 [overflow-wrap:anywhere]"
                >
                    {row.value}
                </td>
            ) : (
                <>
                    <Td mono height={44}>
                        <span className="whitespace-normal">{row.value}</span>
                    </Td>
                    <Td muted height={44} className="max-sm:hidden">
                        {warning}
                        <span className="truncate">{row.details}</span>
                    </Td>
                </>
            )}
            {onRemove && (
                <Td height={44}>
                    {rule && (
                        <RowAction
                            danger
                            disabled={rule.protected}
                            title={rule.protected ? PROTECTED_HINT : undefined}
                            label={`Delete ${rule.value}`}
                            onClick={() => onRemove(rule.fingerprint, `${rule.value} in zone ${rule.zone}`)}
                        >
                            <Trash2 className="size-3.5" />
                        </RowAction>
                    )}
                </Td>
            )}
        </Tr>
    );
}

const VERDICTS: Record<string, { icon: LucideIcon; className: string }> = {
    ACCEPT: { icon: Check, className: 'text-success' },
    DROP: { icon: Ban, className: 'text-danger' },
    REJECT: { icon: Ban, className: 'text-danger' },
};

export function IptablesRules({
    ruleset,
    query,
    protocol,
}: {
    ruleset: IptablesRuleset;
    query: string;
    protocol: ProtocolFilter;
}) {
    const rules = ruleset.rules.filter(
        (rule) =>
            (protocol === 'all' || rule.protocol === '' || rule.protocol === protocol) &&
            Object.values(rule).join(' ').toLowerCase().includes(query),
    );

    return (
        <div className="flex min-h-80 flex-1 flex-col gap-3">
            {ruleset.policies.length > 0 && (
                <Facts
                    className="shrink-0"
                    facts={ruleset.policies.map(({ chain, policy }) => ({
                        key: `${chain} policy`,
                        value: policy,
                    }))}
                />
            )}
            {rules.length === 0 ? (
                <TableEmpty
                    icon={<ShieldCheck className="size-8" strokeWidth={1.5} />}
                    title={ruleset.rules.length > 0 ? 'No rules match' : 'No rules'}
                    hint={ruleset.rules.length > 0 ? undefined : 'The chain policies apply to every packet.'}
                />
            ) : (
                <DataTable
                    storageKey="server-show-iptables"
                    minWidth={940}
                    className="min-h-64"
                    head={
                        <>
                            <Th first width={200}>
                                Chain
                            </Th>
                            <Th width={150}>Action</Th>
                            <Th width={100}>Protocol</Th>
                            <Th width={120}>Port</Th>
                            <Th width={170} icon={<MapPin className="size-3.5" />}>
                                Source
                            </Th>
                            <Th>Match</Th>
                        </>
                    }
                >
                    {rules.map((rule, index) => {
                        const verdict = VERDICTS[rule.target];
                        const Icon = verdict?.icon ?? ArrowRightLeft;

                        return (
                            <Tr key={index}>
                                <Td first mono height={44}>
                                    <span className="truncate" title={rule.chain}>
                                        {rule.chain}
                                    </span>
                                </Td>
                                <Td height={44}>
                                    <Icon aria-hidden className={cn('size-3.5 shrink-0', verdict?.className)} />
                                    <span className="truncate text-xs">{rule.target || '—'}</span>
                                </Td>
                                <Td mono muted height={44}>
                                    <ProtocolLabel protocol={rule.protocol} />
                                </Td>
                                <Td mono height={44}>
                                    {rule.port || '—'}
                                </Td>
                                <Td mono muted height={44}>
                                    {rule.source || 'Anywhere'}
                                </Td>
                                <Td mono muted height={44}>
                                    <span className="truncate" title={rule.match}>
                                        {rule.match || '—'}
                                    </span>
                                </Td>
                            </Tr>
                        );
                    })}
                </DataTable>
            )}
        </div>
    );
}

export function RawRules({ lines, unrecognized }: { lines: string[]; unrecognized: boolean }) {
    const [copied, setCopied] = useState(false);

    useEffect(() => {
        if (!copied) return;
        const timer = setTimeout(() => setCopied(false), 1500);
        return () => clearTimeout(timer);
    }, [copied]);

    if (lines.length === 0) return <TableEmpty title="No matching firewall output" />;

    return (
        <div className={cn(CARD, 'relative flex min-h-64 flex-1 flex-col overflow-hidden')}>
            {unrecognized && (
                <p className="flex min-h-12 shrink-0 items-center border-b border-border/70 py-2 pr-14 pl-5 text-xs text-muted-foreground">
                    Unrecognized format, shown as the server's own output
                </p>
            )}
            <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                aria-label={copied ? 'Copied' : 'Copy'}
                title={copied ? 'Copied' : 'Copy'}
                onClick={() => void copyText(lines.join('\n')).then(setCopied)}
                className="absolute top-2.5 right-2.5 z-10 text-muted-foreground"
            >
                {copied ? <Check /> : <Copy />}
            </Button>
            <span aria-live="polite" className="sr-only">
                {copied && 'Copied'}
            </span>
            <pre
                tabIndex={0}
                aria-label="Firewall output"
                className="min-h-0 flex-1 overflow-auto py-4 pr-14 pl-5 font-mono text-[11.5px]/5 whitespace-pre-wrap text-foreground outline-none [overflow-wrap:anywhere] focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
            >
                {lines.map((line, index) => {
                    const entry = /^(\s+[a-z][a-z -]*:)(.*)$/.exec(line);

                    return (
                        <div key={index}>
                            {entry ? (
                                <>
                                    <span className="text-muted-foreground">{entry[1]}</span>
                                    {entry[2]}
                                </>
                            ) : (
                                <span className={cn(!/^\s/.test(line) && 'font-semibold')}>{line}</span>
                            )}
                        </div>
                    );
                })}
            </pre>
        </div>
    );
}
