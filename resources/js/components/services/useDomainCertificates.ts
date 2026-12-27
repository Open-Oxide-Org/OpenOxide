import { useEffect, useState } from 'react';
import type { DotTone } from '../ui/dot-label';
import type { ServiceDomainItem } from './types';

export interface DomainCertificate {
    domain_id: number;
    state: 'issued' | 'pending' | 'untrusted' | 'error' | 'unknown';
    message: string;
}

const POLL_MS = 4000;

export const SSL_STATUS: Record<DomainCertificate['state'], { tone: DotTone; label: string }> = {
    issued: { tone: 'success', label: 'Issued' },
    pending: { tone: 'warning', label: 'Pending SSL…' },
    untrusted: { tone: 'warning', label: 'Untrusted cert' },
    error: { tone: 'danger', label: 'SSL Error' },
    unknown: { tone: 'muted', label: 'Not checked' },
};

/** Each HTTPS domain's served certificate, re-read while one is still being issued. */
export function useDomainCertificates(serviceId: number, domains: ServiceDomainItem[]) {
    const [certificates, setCertificates] = useState<Record<number, DomainCertificate>>({});
    const [loading, setLoading] = useState(true);
    const [round, setRound] = useState(0);
    // A saved edit changes what is served, so it asks again.
    const version = domains.map((d) => `${d.id}:${d.updated_at}`).join();

    useEffect(() => {
        const controller = new AbortController();
        let timer: number | undefined;
        const load = async () => {
            try {
                const response = await fetch(`/services/${serviceId}/domains/certificates`, {
                    credentials: 'same-origin',
                    headers: { Accept: 'application/json', 'X-Requested-With': 'XMLHttpRequest' },
                    signal: controller.signal,
                });
                if (!response.ok) throw new Error(response.statusText);
                const body = (await response.json()) as { certificates: DomainCertificate[] };
                setCertificates(Object.fromEntries(body.certificates.map((c) => [c.domain_id, c])));
                if (body.certificates.some((c) => c.state === 'pending')) {
                    timer = window.setTimeout(() => void load(), POLL_MS);
                }
            } catch {
                if (controller.signal.aborted) return;
                setCertificates({});
            }
            setLoading(false);
        };
        void load();
        return () => {
            controller.abort();
            window.clearTimeout(timer);
        };
    }, [serviceId, version, round]);

    return { certificates, loading, refresh: () => setRound((n) => n + 1) };
}
