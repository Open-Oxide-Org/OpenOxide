/** The other half of a `www` pair: `www.example.com` for `example.com`, and the reverse. */
export function wwwTwin(host: string): string {
    const name = host.trim().toLowerCase();
    return name.startsWith('www.') ? name.slice(4) : `www.${name}`;
}

interface RoutedDomain {
    id: number;
    host: string;
    port: number;
    service_name: string | null;
}

export function twinDomain<T extends RoutedDomain>(domains: T[], host: string, serviceName: string): T | undefined {
    const twin = wwwTwin(host);
    return domains.find((d) => d.host.toLowerCase() === twin && (d.service_name ?? '') === serviceName);
}

/**
 * The port a new domain starts with: its `www` pair's, else the one the newest route of the same
 * compose service uses, since those are known to work better than the service's stored default.
 */
export function suggestedPort<T extends RoutedDomain>({
    domains,
    host,
    serviceName,
    composePort,
    servicePort,
}: {
    domains: T[];
    host: string;
    serviceName: string;
    composePort?: number;
    servicePort?: number | null;
}): { port: number; from?: string } {
    const routed =
        twinDomain(domains, host, serviceName) ??
        domains.filter((d) => (d.service_name ?? '') === serviceName && d.port).sort((a, b) => b.id - a.id)[0];
    if (routed?.port) return { port: routed.port, from: routed.host };
    return { port: composePort || servicePort || 3000 };
}
