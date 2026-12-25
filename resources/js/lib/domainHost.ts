import type { DnsZoneOption } from './domainValidation';

const LOCAL_SUFFIXES = ['.localhost', '.local', '.internal', '.lan', '.home.arpa', '.test', '.invalid'];

/** Drops what people paste around a hostname: scheme, path, port and the trailing dot. */
export function cleanHost(value: string): string {
    return value
        .trim()
        .replace(/^[a-z][a-z0-9+.-]*:\/\//i, '')
        .replace(/[/?#].*$/, '')
        .replace(/:\d*$/, '')
        .replace(/\.+$/, '')
        .toLowerCase();
}

export function zoneCovers(zone: string, host: string): boolean {
    const name = cleanHost(zone);
    const full = cleanHost(host);
    return full === name || full.endsWith(`.${name}`);
}

/** The zones with the longest name covering `host`; two providers may both hold it. */
export function longestZones(zones: DnsZoneOption[], host: string): DnsZoneOption[] {
    const covering = zones.filter((zone) => zoneCovers(zone.name, host));
    const longest = Math.max(0, ...covering.map((zone) => zone.name.length));
    return covering.filter((zone) => zone.name.length === longest);
}

/** The zone a host belongs to: the picked one, else the only candidate. Never a guess between two. */
export function zoneFor(zones: DnsZoneOption[], host: string, picked: number | null): DnsZoneOption | null {
    const covering = longestZones(zones, host);
    return covering.find((zone) => zone.id === picked) ?? (covering.length === 1 ? covering[0] : null);
}

export function subdomainOf(host: string, zone: DnsZoneOption): string {
    return host.toLowerCase() === zone.name.toLowerCase() ? '' : host.slice(0, -(zone.name.length + 1));
}

export function joinHost(subdomain: string, zone: DnsZoneOption): string {
    const label = subdomain.trim();
    return label === '' || label === '@' ? zone.name : `${label}.${zone.name}`;
}

/** Shared preview and local names, which have no DNS to manage and no certificate worth asking for. */
export function isLocalOrPreviewHost(host: string): boolean {
    const name = cleanHost(host);
    return (
        name === 'localhost' ||
        /^\d{1,3}(\.\d{1,3}){3}$/.test(name) ||
        name.endsWith('.sslip.io') ||
        LOCAL_SUFFIXES.some((suffix) => name.endsWith(suffix))
    );
}
