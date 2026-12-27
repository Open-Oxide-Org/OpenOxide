export interface Ban {
    ip: string;
    /** Host time; null for a permanent ban, or when the host did not say. */
    until: string | null;
    permanent: boolean;
}

export interface LogSource {
    kind: 'files' | 'journal' | 'unknown';
    detail: string;
}

export interface Jail {
    name: string;
    currently_failed: number;
    total_failed: number;
    currently_banned: number;
    total_banned: number;
    source: LogSource;
    ignored: string[];
    banned: Ban[];
    panel_whitelisted: boolean;
}

export interface Fail2banReport {
    service: 'missing' | 'stopped' | 'running';
    version: string | null;
    installable: boolean;
    jails: Jail[];
    /** Empty when the panel cannot tell its own address. */
    panel_ips: string[];
    your_ip: string | null;
}

export interface JailDetail {
    name: string;
    /** Seconds; negative is permanent. */
    bantime: number | null;
    findtime: number | null;
    maxretry: number | null;
    ignored: string[];
    actions: string[];
    source: LogSource;
}
