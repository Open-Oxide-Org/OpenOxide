import { CheckCircle2, Info, List, Loader2, Pencil, RefreshCw, TriangleAlert } from 'lucide-react';
import { type ClipboardEvent, Fragment, type ReactNode, useCallback, useEffect, useRef, useState } from 'react';
import { csrfToken } from '../../lib/csrfToken';
import { cleanHost, joinHost, longestZones, subdomainOf, zoneCovers, zoneFor } from '../../lib/domainHost';
import type { DnsRecordSuggestion, DnsZoneOption, DomainValidation, DomainZones } from '../../lib/domainValidation';
import { cn } from '../../lib/utils';
import { DnsType, ProviderLogo, providerLabel } from '../shared/dns';
import { Button } from '../ui/button';
import { Checkbox } from '../ui/checkbox';
import { SearchSelect } from '../ui/search-select';
import { Switch } from '../ui/switch';
import { HostSuggestInput } from './HostSuggestInput';

const MANUAL = '__manual__';

const POLL_DELAYS = [2000, 5000, 10000];

export function IconButton({
    label,
    onClick,
    disabled,
    children,
}: {
    label: string;
    onClick: () => void;
    disabled?: boolean;
    children: ReactNode;
}) {
    return (
        <Button
            type="button"
            variant="ghost"
            size="icon"
            aria-label={label}
            title={label}
            onClick={onClick}
            disabled={disabled}
            className="size-7 shrink-0 rounded-[5px] text-muted-foreground hover:text-foreground"
        >
            {children}
        </Button>
    );
}

export function ToggleRow({
    label,
    hint,
    checked,
    onCheckedChange,
    disabled,
}: {
    label: string;
    hint: string;
    checked: boolean;
    onCheckedChange: (checked: boolean) => void;
    disabled?: boolean;
}) {
    return (
        <div className="flex items-center justify-between gap-3">
            <div className="flex min-w-0 flex-col gap-0.5">
                <span className="text-xs font-medium text-foreground">{label}</span>
                <span className="text-[11px] leading-snug break-words text-muted-foreground">{hint}</span>
            </div>
            <Switch aria-label={label} checked={checked} onCheckedChange={onCheckedChange} disabled={disabled} />
        </div>
    );
}

/**
 * Where zones are read from: a service's own endpoints, or any pair answering with `DomainZones`.
 * `syncUrl` defaults to `<zonesUrl>/sync`.
 */
export type DomainZoneSource =
    | { serviceId: number; zonesUrl?: string; syncUrl?: string }
    | { serviceId?: never; zonesUrl: string; syncUrl?: string };

/** The workspace's cached DNS zones; an empty cache is filled once, when the form opens. */
export function useDomainZones({
    serviceId,
    zonesUrl = `/services/${serviceId}/domain-zones`,
    syncUrl = `${zonesUrl}/sync`,
}: DomainZoneSource) {
    const [data, setData] = useState<DomainZones | null>(null);
    const [syncing, setSyncing] = useState(false);
    const [error, setError] = useState<string | null>(null);
    const loaded = useRef<string | null>(null);

    const load = useCallback(
        async (sync: boolean): Promise<DomainZones | null> => {
            const response = await fetch(sync ? syncUrl : zonesUrl, {
                method: sync ? 'POST' : 'GET',
                credentials: 'same-origin',
                headers: {
                    Accept: 'application/json',
                    'X-Requested-With': 'XMLHttpRequest',
                    ...(sync ? { 'X-XSRF-TOKEN': csrfToken() } : {}),
                },
            }).catch(() => null);
            if (!response?.ok) {
                setError(
                    response?.status === 429
                        ? 'Too many refreshes. Try again in a minute.'
                        : 'Could not load your domains.',
                );
                return null;
            }
            const zones = (await response.json()) as DomainZones;
            setData(zones);
            setError(null);
            return zones;
        },
        [zonesUrl, syncUrl],
    );

    // A few looks for what the background sync brings in; a failing provider is then left alone.
    const polls = useRef(0);
    useEffect(() => {
        if (!data?.refreshing || data.errors.length > 0 || polls.current >= POLL_DELAYS.length) return;
        const timer = setTimeout(() => {
            polls.current += 1;
            void load(false);
        }, POLL_DELAYS[polls.current]);
        return () => clearTimeout(timer);
    }, [data, load]);

    const sync = useCallback(async () => {
        setSyncing(true);
        await load(true);
        setSyncing(false);
    }, [load]);

    useEffect(() => {
        if (loaded.current === zonesUrl) return;
        loaded.current = zonesUrl;
        void load(false).then((cached) => {
            if (cached?.has_providers && cached.zones.length === 0) void sync();
        });
    }, [zonesUrl, load, sync]);

    return { data, syncing, error, sync };
}

type Tone = 'ok' | 'warning' | 'info';

function Line({ tone, children }: { tone: Tone; children: ReactNode }) {
    const Icon = tone === 'ok' ? CheckCircle2 : tone === 'warning' ? TriangleAlert : Info;
    return (
        <div
            role="status"
            className={cn(
                'flex items-start gap-2 text-[11px] leading-snug',
                tone === 'ok' && 'text-emerald-700 dark:text-emerald-400',
                tone === 'warning' && 'text-amber-700 dark:text-amber-400',
                tone === 'info' && 'text-muted-foreground',
            )}
        >
            <Icon className="mt-px size-3.5 shrink-0" />
            <span className="min-w-0 break-words">{children}</span>
        </div>
    );
}

function DnsLine({ validation, host }: { validation: DomainValidation; host: string }) {
    const dns = validation.dns!;
    const current = dns.records.map((record, index) => (
        <Fragment key={index}>
            {index > 0 && ', '}
            <DnsType type={record.record_type} /> → {record.content}
        </Fragment>
    ));
    const zoneLink = (
        <a
            href={`/dns-zones/${dns.zone.id}`}
            target="_blank"
            rel="noreferrer"
            className="font-medium underline underline-offset-2"
        >
            Open the zone
        </a>
    );

    switch (dns.state) {
        case 'matches':
            return <Line tone="ok">Already points here. DNS will not be changed.</Line>;
        case 'wildcard':
            return <Line tone="ok">Covered by the wildcard {dns.records[0]?.name}. DNS will not be changed.</Line>;
        case 'conflict':
            return (
                <Line tone="warning">
                    Currently {current}. It will not be overwritten. {zoneLink}
                </Line>
            );
        case 'read_only':
            return (
                <Line tone="warning">
                    Managed in the {providerLabel(dns.zone.provider_type)} console ({current}). DNS will not be changed.
                </Line>
            );
        default:
            return dns.records.length ? (
                <Line tone="info">
                    A record for {host} would override the wildcard {dns.records[0].name} ({current}).
                </Line>
            ) : null;
    }
}

interface DomainHostFieldProps {
    zones: ReturnType<typeof useDomainZones>;
    host: string;
    onHostChange: (host: string) => void;
    pickedZone: number | null;
    onPickZone: (id: number | null) => void;
    manual: boolean;
    onManualChange: (manual: boolean) => void;
    /** A complete host was settled on: a zone was picked, or the input lost focus. */
    onSettle: (host: string, zone: number | null) => void;
    validation: DomainValidation | null;
    createRecord: boolean;
    onCreateRecordChange: (create: boolean) => void;
    /** sslip and local hosts have no DNS to manage. */
    managed: boolean;
    saveError: string | null;
    actions: ReactNode;
    generateHint: string | null;
}

export function DomainHostField({
    zones,
    host,
    onHostChange,
    pickedZone,
    onPickZone,
    manual,
    onManualChange,
    onSettle,
    validation,
    createRecord,
    onCreateRecordChange,
    managed,
    saveError,
    actions,
    generateHint,
}: DomainHostFieldProps) {
    const list = zones.data?.zones ?? [];
    const records = zones.data?.records ?? [];
    const picker = !manual && list.length > 0;
    // The picked zone stays while it still holds the host, so typing "dev" under example.com does not
    // jump to a dev.example.com zone; losing focus settles on the longest one.
    const picked = list.find((z) => z.id === pickedZone && (host === '' || zoneCovers(z.name, host)));
    const zone = picked ?? zoneFor(list, host, pickedZone);
    const ambiguous = !zone && longestZones(list, host).length > 1;

    /** Takes a whole hostname, choosing its zone when only one can be meant. */
    const adopt = (value: string) => {
        const next = cleanHost(value);
        const found = zoneFor(list, next, pickedZone);
        onHostChange(next);
        if (found) onPickZone(found.id);
        return found;
    };

    const settle = () => {
        let next = cleanHost(host);
        // A bare label beside a chosen zone is already joined; `@` there means the apex.
        if (zone && next === `@.${zone.name}`) next = zone.name;
        if (zone && next.endsWith(`.${zone.name}.${zone.name}`)) next = next.slice(0, -(zone.name.length + 1));
        const found = adopt(next);
        if (next.includes('.')) onSettle(next, found?.id ?? null);
    };

    /** A picked name fills its zone and label together, so nothing is left to type. */
    const pickRecord = (record: DnsRecordSuggestion) => {
        if (manual) onManualChange(false);
        onPickZone(record.zone_id);
        onHostChange(record.name);
        onSettle(record.name, record.zone_id);
    };

    const paste = (event: ClipboardEvent<HTMLInputElement>) => {
        const text = event.clipboardData.getData('text').trim();
        const next = cleanHost(text);
        // Only a whole hostname or URL replaces the box; a label is pasted as typed.
        if (!next.includes('.') || (picker && longestZones(list, next).length === 0 && !text.includes('://'))) return;
        event.preventDefault();
        if (picker && longestZones(list, next).length === 0) onManualChange(true);
        const found = adopt(next);
        onSettle(next, found?.id ?? null);
    };

    const pick = (value: string) => {
        if (value === MANUAL) {
            onManualChange(true);
            return;
        }
        const chosen = list.find((z) => z.id === Number(value)) as DnsZoneOption;
        const covered = longestZones(list, host).some((z) => z.id === chosen.id);
        const next = covered ? host : joinHost(zone ? subdomainOf(host, zone) : cleanHost(host), chosen);
        onPickZone(chosen.id);
        onHostChange(next);
        onSettle(next, chosen.id);
    };

    const inputClass =
        'h-full min-w-0 flex-1 bg-transparent px-3 font-mono text-sm text-foreground outline-none placeholder:text-muted-foreground';
    const boxClass =
        'flex h-9 items-center gap-0.5 rounded-md border border-input bg-card pr-1 transition-colors focus-within:border-foreground/40 focus-within:ring-2 focus-within:ring-ring/30';
    const dns = managed ? (validation?.dns ?? null) : null;
    const failed = validation && !validation.valid;

    return (
        <div className="flex min-w-0 flex-col gap-1.5">
            <span className="text-xs font-medium text-foreground">Host</span>
            {picker ? (
                <>
                    <div className={boxClass}>
                        <HostSuggestInput
                            aria-label="Subdomain"
                            value={zone ? subdomainOf(host, zone) : host}
                            onValueChange={(value) => onHostChange(zone ? joinHost(value, zone) : value)}
                            zone={zone}
                            zones={list}
                            records={records}
                            onPick={pickRecord}
                            onBlur={settle}
                            onPaste={paste}
                            placeholder="subdomain (empty for root)"
                            className={inputClass}
                        />
                        {actions}
                    </div>
                    <div className="flex items-center gap-1">
                        <span aria-hidden className="font-mono text-sm text-muted-foreground">
                            .
                        </span>
                        <SearchSelect
                            searchable
                            aria-label="Domain"
                            placeholder="Select a domain"
                            searchPlaceholder="Search domains…"
                            className="min-w-0 flex-1"
                            value={zone ? String(zone.id) : ''}
                            onValueChange={pick}
                            options={[
                                ...list.map((z) => ({
                                    value: String(z.id),
                                    label: z.name,
                                    detail: `${providerLabel(z.provider_type)} – ${z.provider_name}`,
                                    icon: <ProviderLogo type={z.provider_type} />,
                                })),
                                {
                                    value: MANUAL,
                                    label: 'Type another domain…',
                                    icon: <Pencil className="size-4 text-muted-foreground" />,
                                },
                            ]}
                        />
                        <IconButton label="Refresh domains" onClick={() => void zones.sync()} disabled={zones.syncing}>
                            <RefreshCw className={cn('size-4', zones.syncing && 'animate-spin')} />
                        </IconButton>
                    </div>
                    {host && <span className="font-mono text-[11px] break-all text-muted-foreground">{host}</span>}
                </>
            ) : (
                <div className={boxClass}>
                    <HostSuggestInput
                        aria-label="Host"
                        value={host}
                        onValueChange={onHostChange}
                        zone={null}
                        zones={list}
                        records={records}
                        onPick={pickRecord}
                        onBlur={settle}
                        onPaste={paste}
                        placeholder="app.example.com"
                        className={inputClass}
                    />
                    {list.length > 0 && (
                        <IconButton label="Choose from your domains" onClick={() => onManualChange(false)}>
                            <List className="size-4" />
                        </IconButton>
                    )}
                    {actions}
                </div>
            )}
            {generateHint && <span className="text-[11px] leading-snug text-muted-foreground">{generateHint}</span>}
            {zones.syncing && (
                <span className="flex items-center gap-1.5 text-[11px] text-muted-foreground">
                    <Loader2 className="size-3 animate-spin" /> Reading your domains…
                </span>
            )}
            {zones.data && !zones.data.has_providers && (
                <span className="text-[11px] leading-snug text-muted-foreground">
                    <a
                        href="/dns-providers"
                        target="_blank"
                        rel="noreferrer"
                        className="font-medium underline underline-offset-2 hover:text-foreground"
                    >
                        Connect a DNS provider
                    </a>{' '}
                    to pick domains and create records automatically.
                </span>
            )}
            {zones.error && <Line tone="warning">{zones.error}</Line>}
            {zones.data?.errors.map((error) => (
                <Line key={error.provider_name} tone="warning">
                    {error.provider_name}: {error.message}
                </Line>
            ))}
            {managed && ambiguous && <Line tone="info">Two providers hold this domain. Pick the one to use.</Line>}

            {validation && (
                <Line tone={validation.valid && !validation.warning ? 'ok' : 'warning'}>
                    {validation.message}
                    {failed && validation.expected_ip && !dns && (
                        <span className="block font-mono">
                            DNS <DnsType type="A" /> record: {host} → {validation.expected_ip}
                        </span>
                    )}
                </Line>
            )}
            {validation?.warning && <Line tone="warning">{validation.warning}</Line>}
            {managed && validation?.dns_error && (
                <Line tone="warning">Could not read DNS records. {validation.dns_error}</Line>
            )}
            {dns && <DnsLine validation={validation!} host={host} />}
            {dns?.state === 'missing' && (
                <div className="flex items-start gap-2 pt-2">
                    <Checkbox
                        id="create-dns-record"
                        aria-label="Create DNS record if it doesn't exist"
                        checked={createRecord}
                        onCheckedChange={onCreateRecordChange}
                        disabled={!validation!.expected_ip}
                        className="mt-px"
                    />
                    <label htmlFor="create-dns-record" className="flex min-w-0 cursor-pointer flex-col gap-0.5">
                        <span className="text-xs font-medium text-foreground">
                            Create DNS record if it doesn&apos;t exist
                        </span>
                        <span className="text-[11px] leading-snug break-words text-muted-foreground">
                            {validation!.expected_ip ? (
                                <>
                                    <DnsType type="A" /> · {host} → {validation!.expected_ip} ·{' '}
                                    {providerLabel(dns.zone.provider_type)} · DNS only
                                </>
                            ) : (
                                'This server has no public IPv4.'
                            )}
                        </span>
                    </label>
                </div>
            )}
            {saveError && <Line tone="warning">{saveError}</Line>}
        </div>
    );
}
