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
    TriangleAlert,
} from 'lucide-react';
import { useEffect, useState } from 'react';
import { copyText } from '../../../lib/clipboard';
import { cn } from '../../../lib/utils';
import { Button } from '../../ui/button';
import { DataTable, TableEmpty, Td, Th, Tr } from '../../ui/table';
import type { FirewalldPort, FirewalldZone, IptablesRuleset } from './firewallText';

type ProtocolFilter = 'all' | 'tcp' | 'udp';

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

function Facts({ facts, className }: { facts: { key: string; value: string }[]; className?: string }) {
    return (
        <dl className={cn('flex flex-wrap gap-x-6 gap-y-1.5 text-xs', className)}>
            {facts.map((fact) => (
                <div key={fact.key} className="flex min-w-0 items-baseline gap-2">
                    <dt className="shrink-0 text-muted-foreground first-letter:uppercase">
                        {fact.key.replaceAll('-', ' ').replace('icmp', 'ICMP')}
                    </dt>
                    <dd className="min-w-0 font-mono break-all text-foreground/80 tabular-nums">{fact.value}</dd>
                </div>
            ))}
        </dl>
    );
}

function Attached({ icon: Icon, label, values }: { icon: LucideIcon; label: string; values: string[] }) {
    if (values.length === 0) return null;

    return (
        <span className="flex min-w-0 flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
            <Icon aria-hidden className="size-3.5 shrink-0" />
            <span className="sr-only">{label}</span>
            {values.map((value) => (
                <span key={value} title={label} className="font-mono break-all text-foreground">
                    {value}
                </span>
            ))}
        </span>
    );
}

export function FirewalldZones({
    zones,
    query,
    protocol,
}: {
    zones: FirewalldZone[];
    query: string;
    protocol: ProtocolFilter;
}) {
    return (
        <div className="flex shrink-0 flex-col gap-8">
            {zones.map((zone) => (
                <Zone key={zone.name} zone={zone} query={query} protocol={protocol} />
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
}

function portRow(kind: string, entry: FirewalldPort): ZoneRow {
    const size = rangeSize(entry.port);

    return {
        icon: Plug,
        name: size > 1 ? `${kind} range` : kind,
        value: `${entry.port}/${entry.protocol}`,
        details: size > 1 ? `${size.toLocaleString('en-US')} ports` : (knownPort(entry) ?? 'Single port'),
        wide: size >= WIDE_RANGE,
    };
}

function zoneRows(zone: FirewalldZone, query: string, protocol: ProtocolFilter): ZoneRow[] {
    const speaks = (ports: string) => protocol === 'all' || ports.includes(`/${protocol}`);
    const lines = (name: string, icon: LucideIcon, values: string[]) =>
        values.map((value): ZoneRow => ({ icon, name, value }));

    const services = zone.services.map((name): ZoneRow => {
        const hint = SERVICES[name];
        return {
            icon: hint?.icon ?? Shield,
            name,
            service: true,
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

function Zone({ zone, query, protocol }: { zone: FirewalldZone; query: string; protocol: ProtocolFilter }) {
    const rows = zoneRows(zone, query, protocol);
    const filtered = query !== '' || protocol !== 'all';

    return (
        <article className="flex shrink-0 flex-col gap-2.5" data-zone={zone.name}>
            <header className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
                <h4 className="min-w-0 truncate text-[13px] font-medium text-foreground">{zone.name}</h4>
                {zone.flags.length > 0 && (
                    <span className="text-xs text-muted-foreground">{zone.flags.join(' · ')}</span>
                )}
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
                        <>
                            <Th first width={260} className="max-sm:w-1/2!" icon={<Shield className="size-3.5" />}>
                                Rule
                            </Th>
                            <Th width={280} className="max-sm:w-1/2!" icon={<Plug className="size-3.5" />}>
                                Port
                            </Th>
                            <Th className="max-sm:hidden" icon={<MessageSquare className="size-3.5" />}>
                                Details
                            </Th>
                        </>
                    }
                    footer={zone.options.length > 0 && <Facts facts={zone.options} className="px-5 py-2.5" />}
                >
                    {rows.map((row, index) => (
                        <ZoneTableRow key={index} row={row} />
                    ))}
                    {rows.length === 0 && (
                        <tr>
                            <td colSpan={3} className="px-5 py-8 text-center text-xs text-muted-foreground">
                                {filtered
                                    ? 'Nothing in this zone matches.'
                                    : 'Nothing is explicitly allowed in this zone.'}
                            </td>
                        </tr>
                    )}
                </DataTable>
            </div>
        </article>
    );
}

function ZoneTableRow({ row }: { row: ZoneRow }) {
    const warning = row.wide && (
        <TriangleAlert aria-label="Wide range" className="size-3.5 shrink-0 text-amber-600 dark:text-amber-400" />
    );

    return (
        <Tr>
            <Td first height={44}>
                <row.icon aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
                <div className="min-w-0">
                    <p className={cn('truncate', row.service && 'font-mono text-xs')} title={row.name}>
                        {row.name}
                    </p>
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
        </Tr>
    );
}

const VERDICTS: Record<string, { icon: LucideIcon; className: string }> = {
    ACCEPT: { icon: Check, className: 'text-emerald-600 dark:text-emerald-400' },
    DROP: { icon: Ban, className: 'text-rose-600 dark:text-rose-400' },
    REJECT: { icon: Ban, className: 'text-rose-600 dark:text-rose-400' },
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
                                    {rule.protocol.toUpperCase() || 'Any'}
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
                className="absolute top-2 right-2 z-10"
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
