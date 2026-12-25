import { Combobox } from '@base-ui/react/combobox';
import { SearchIcon } from 'lucide-react';
import { type ComponentProps, type FocusEvent, useRef, useState } from 'react';
import { subdomainOf } from '../../lib/domainHost';
import type { DnsRecordSuggestion, DnsZoneOption } from '../../lib/domainValidation';
import { DnsType, ProviderLogo, providerLabel } from '../shared/dns';

/** Rows mounted at once; the rest are reached by searching. */
const LIMIT = 50;

type HostSuggestInputProps = Omit<ComponentProps<'input'>, 'value' | 'onChange' | 'onBlur'> & {
    value: string;
    onValueChange: (value: string) => void;
    /** Focus left both the input and the list. */
    onBlur: () => void;
    /** The chosen zone, whose names alone are offered until something is searched. */
    zone: DnsZoneOption | null | undefined;
    zones: DnsZoneOption[];
    /** Already sorted: names reaching this server first. */
    records: DnsRecordSuggestion[];
    onPick: (record: DnsRecordSuggestion) => void;
};

/** The host input with the cached DNS names under it; it filters locally and accepts any text. */
export function HostSuggestInput({
    value,
    onValueChange,
    onBlur,
    zone,
    zones,
    records,
    onPick,
    ...input
}: HostSuggestInputProps) {
    const [wanted, setWanted] = useState(false);
    // The box filters only once typed in, so focusing a filled one still lists every name.
    const [typed, setTyped] = useState(false);
    const [search, setSearch] = useState('');
    const hostRef = useRef<HTMLInputElement>(null);
    const searchRef = useRef<HTMLInputElement>(null);
    const popupRef = useRef<HTMLDivElement>(null);

    const zoneOf = (record: DnsRecordSuggestion) => zones.find((z) => z.id === record.zone_id);
    const needle = search.trim().toLowerCase();
    const query = typed ? value.trim().toLowerCase() : '';
    // A search looks through every zone and field; typing a host stays within the chosen zone.
    const matches = records.filter((record) => {
        if (needle) {
            const provider = zoneOf(record);
            return [
                record.name,
                record.content,
                record.record_type,
                provider?.provider_name,
                provider && providerLabel(provider.provider_type),
            ].some((field) => field?.toLowerCase().includes(needle));
        }
        if (zone && record.zone_id !== zone.id) return false;
        return (zone ? subdomainOf(record.name, zone) : record.name).includes(query);
    });
    const shown = matches.slice(0, LIMIT);
    // A typed name nothing matches is a new one, so the list steps aside.
    const open = wanted && records.length > 0 && (shown.length > 0 || needle !== '' || query === '');

    const show = () => {
        setSearch('');
        setWanted(true);
    };

    const leave = (event: FocusEvent) => {
        const next = event.relatedTarget;
        if (next && (next === hostRef.current || popupRef.current?.contains(next))) return;
        setWanted(false);
        onBlur();
    };

    return (
        <Combobox.Root
            items={shown}
            filter={null}
            autoHighlight
            value={null}
            inputValue={search}
            onInputValueChange={(next) => setSearch(next)}
            open={open}
            onOpenChange={(next, { reason }) => {
                // Focus decides the rest: a press on the host input counts as outside the popup.
                if (next || reason !== 'escape-key') return;
                setWanted(false);
                hostRef.current?.focus();
            }}
        >
            <input
                {...input}
                ref={hostRef}
                value={value}
                autoCapitalize="none"
                autoComplete="off"
                spellCheck={false}
                aria-haspopup="listbox"
                onChange={(event) => {
                    setTyped(true);
                    show();
                    onValueChange(event.target.value);
                }}
                onFocus={(event) => {
                    // Coming back from the list is not a new visit.
                    if (popupRef.current?.contains(event.relatedTarget)) return;
                    setTyped(false);
                    show();
                }}
                onClick={() => setWanted(true)}
                onKeyDown={(event) => {
                    if (event.key === 'ArrowDown' && records.length > 0) {
                        event.preventDefault();
                        setWanted(true);
                        requestAnimationFrame(() => searchRef.current?.focus());
                    } else if (event.key === 'Escape' && open) {
                        event.preventDefault();
                        event.stopPropagation();
                        setWanted(false);
                    }
                }}
                onBlur={leave}
            />
            <Combobox.Portal>
                <Combobox.Positioner
                    anchor={hostRef}
                    align="start"
                    sideOffset={8}
                    className="isolate z-50 outline-none"
                >
                    <Combobox.Popup
                        ref={popupRef}
                        initialFocus={false}
                        finalFocus={false}
                        // Presses on the list itself must not take focus from the inputs.
                        onMouseDown={(event) => {
                            if (event.target !== searchRef.current) event.preventDefault();
                        }}
                        onBlur={leave}
                        className="popup-motion flex max-h-[min(18rem,var(--available-height))] w-(--anchor-width) min-w-56 flex-col overflow-hidden rounded-xl border border-border/80 bg-popover text-popover-foreground shadow-[0_0_0_0.5px_rgba(0,0,0,0.04),0_2px_4px_-1px_rgba(0,0,0,0.05),0_12px_28px_-6px_rgba(0,0,0,0.14)] outline-none"
                    >
                        <div className="flex items-center gap-2 border-b border-border/60 px-3">
                            <SearchIcon className="size-4 shrink-0 text-muted-foreground/70" />
                            <Combobox.Input
                                ref={searchRef}
                                aria-label="Search DNS records"
                                placeholder="Search name, target, type, provider…"
                                className="h-10 w-full min-w-0 bg-transparent text-[13px] outline-none placeholder:text-muted-foreground"
                            />
                        </div>
                        <Combobox.Empty>
                            <p className="px-3 py-6 text-center text-[13px] text-muted-foreground">
                                No matching records.
                            </p>
                        </Combobox.Empty>
                        <Combobox.List className="flex min-h-0 flex-col gap-px overflow-y-auto p-1 data-empty:p-0">
                            {(record: DnsRecordSuggestion) => {
                                const provider = zoneOf(record);
                                return (
                                    <Combobox.Item
                                        key={`${record.zone_id}:${record.name}`}
                                        value={record}
                                        onClick={() => {
                                            setTyped(false);
                                            // Focus returns first, as it reopens the list.
                                            hostRef.current?.focus();
                                            setWanted(false);
                                            onPick(record);
                                        }}
                                        className="flex shrink-0 cursor-pointer items-center gap-2.5 rounded-lg px-2.5 py-1.5 outline-none select-none data-highlighted:bg-accent/70 data-highlighted:text-accent-foreground"
                                    >
                                        {provider && (
                                            <span className="flex shrink-0">
                                                <ProviderLogo type={provider.provider_type} />
                                            </span>
                                        )}
                                        <span className="flex min-w-0 flex-1 flex-col">
                                            <span className="truncate font-mono text-[13px]">{record.name}</span>
                                            <span
                                                className="truncate text-[11px] text-muted-foreground"
                                                title={provider?.provider_name}
                                            >
                                                {provider && `${providerLabel(provider.provider_type)} · `}
                                                <DnsType type={record.record_type} /> → {record.content}
                                            </span>
                                        </span>
                                        {record.points_to_server && (
                                            <span
                                                title="This server"
                                                className="flex shrink-0 items-center gap-1.5 text-[11px] text-muted-foreground"
                                            >
                                                <span aria-hidden className="size-1.5 rounded-full bg-emerald-500" />
                                                <span className="max-sm:sr-only">This server</span>
                                            </span>
                                        )}
                                    </Combobox.Item>
                                );
                            }}
                        </Combobox.List>
                        {matches.length > LIMIT && (
                            <p className="border-t border-border/60 px-3 py-1.5 text-[11px] text-muted-foreground">
                                Shows {LIMIT} of {matches.length}. Search to narrow.
                            </p>
                        )}
                    </Combobox.Popup>
                </Combobox.Positioner>
            </Combobox.Portal>
        </Combobox.Root>
    );
}
