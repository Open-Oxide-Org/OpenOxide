import { csrfToken } from './csrfToken';

export interface DomainCheck {
    kind:
        | 'public_host'
        | 'https_entrypoint'
        | 'acme_email'
        | 'proxy'
        | 'cloudflare'
        | 'ports'
        | 'certificate'
        | 'www_port'
        | 'upstream';
    status: 'ok' | 'warning' | 'failed';
    message: string;
}

export interface DnsZoneOption {
    id: number;
    name: string;
    provider_name: string;
    provider_type: string;
}

export interface DnsRecordSuggestion {
    zone_id: number;
    name: string;
    record_type: 'A' | 'AAAA' | 'CNAME';
    content: string;
    points_to_server: boolean;
}

export interface DomainZones {
    zones: DnsZoneOption[];
    /** Existing names, those reaching this server first. Absent from other zone sources. */
    records?: DnsRecordSuggestion[];
    /** The cache is stale and is being re-read in the background. */
    refreshing?: boolean;
    has_providers: boolean;
    errors: { provider_name: string; message: string }[];
}

export interface DomainDns {
    zone: DnsZoneOption;
    state: 'missing' | 'matches' | 'wildcard' | 'conflict' | 'read_only';
    records: { name: string; record_type: 'A' | 'AAAA' | 'CNAME'; content: string }[];
}

export interface DomainValidation {
    valid: boolean;
    resolved_ips: string[];
    expected_ip: string | null;
    message: string;
    warning?: string | null;
    checks?: DomainCheck[];
    dns?: DomainDns | null;
    dns_error?: string | null;
}

export interface DomainValidationRequest {
    host: string;
    server_id: number | null | undefined;
    https: boolean;
    certificate_type: string;
    custom_entrypoint: string | null | undefined;
    dns_zone_id?: number | null;
    port?: number | null;
    path?: string;
    service_name?: string | null;
}

export function failedCheck(validation: DomainValidation): DomainCheck | undefined {
    return validation.checks?.find((check) => check.status === 'failed');
}

/** A rejected host comes back as an invalid result; only a failed request throws. */
export async function validateDomain(serviceId: number, request: DomainValidationRequest): Promise<DomainValidation> {
    const response = await fetch(`/services/${serviceId}/domains/validate`, {
        method: 'POST',
        credentials: 'same-origin',
        headers: {
            'Content-Type': 'application/json',
            Accept: 'application/json',
            'X-Requested-With': 'XMLHttpRequest',
            'X-XSRF-TOKEN': csrfToken(),
        },
        body: JSON.stringify(request),
    });
    if (response.ok) return (await response.json()) as DomainValidation;
    const body = await response.json().catch(() => null);
    return {
        valid: false,
        resolved_ips: [],
        expected_ip: null,
        message: String(body?.errors?.host?.[0] ?? body?.message ?? 'Could not validate the domain.'),
    };
}
