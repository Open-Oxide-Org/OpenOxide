import { type AuditChange, detailLabel } from './auditMetadata';
import { describeCron } from './cron';

export interface AuditValue {
    text: string;
    /** A hex color to show as a swatch beside its name. */
    color?: string;
}

export type AuditChangeRow = { label: string } & (
    | { kind: 'changed'; old: AuditValue; new: AuditValue }
    | { kind: 'added'; new: AuditValue }
    | { kind: 'removed'; old: AuditValue }
    /** A yes/no setting. */
    | { kind: 'on' | 'off' }
    /** Kept secret, so only the fact of the change is known. */
    | { kind: 'hidden' }
);

/** Names that reading the field out does not give. */
const LABELS: Record<string, string> = {
    api_url: 'API URL',
    cpu_limit: 'CPU limit',
    cpu_reservation: 'CPU reservation',
    cron_expression: 'Schedule',
    db_kind: 'Database type',
    db_name: 'Database name',
    db_password: 'Database password',
    db_type: 'Database type',
    db_user: 'Database user',
    drop_archive_name: 'Uploaded archive',
    drop_archive_size: 'Archive size',
    env_vars: 'Environment variables',
    https: 'HTTPS',
    is_static_spa: 'Single-page app',
    keep_latest: 'Backups to keep',
    proxy_acme_email: 'Certificate email',
    proxy_http_redirect: 'HTTP to HTTPS redirect',
    proxy_https_enabled: 'Proxy HTTPS',
    repo_url: 'Repository URL',
    registry_url: 'Registry URL',
    sqld_node: 'libSQL node role',
    sqld_primary_url: 'libSQL primary URL',
    ssh_key: 'SSH key',
    ttl: 'TTL',
    turn_off: 'Stop service during backup',
    url: 'URL',
    MemoryBytes: 'Memory',
    NanoCPUs: 'CPU',
    OS: 'OS',
};

/** Fields whose value is one of a fixed set of words in the code. */
const ENUMS = new Set([
    'build_type',
    'certificate_type',
    'compose_type',
    'db_kind',
    'db_type',
    'deploy_mode',
    'encryption',
    'kind',
    'log_driver',
    'mount_type',
    'protocol',
    'provider',
    'provider_type',
    'proxy_mode',
    'publish_mode',
    'restart_policy',
    'role',
    'scope',
    'shell_type',
    'source_type',
    'sqld_node',
    'status',
    'swarm_last_update_state',
    'targets',
    'Condition',
    'FailureAction',
    'Mode',
    'Order',
    'Protocol',
    'PublishMode',
]);

const ENUM_NAMES: Record<string, string> = {
    build_cache: 'Build cache',
    dnsrr: 'DNS round robin',
    github: 'GitHub',
    gitlab: 'GitLab',
    letsencrypt: "Let's Encrypt",
    libsql: 'libSQL',
    mariadb: 'MariaDB',
    mongo: 'MongoDB',
    mongodb: 'MongoDB',
    mysql: 'MySQL',
    postgres: 'PostgreSQL',
    s3: 'S3',
    smtp: 'SMTP',
    ssl: 'SSL',
    tcp: 'TCP',
    tls: 'TLS',
    udp: 'UDP',
    vip: 'Virtual IP',
};

const enumName = (value: string) => ENUM_NAMES[value] ?? detailLabel(value.replace(/-/g, '_'));

const plural = (count: number, unit: string) => `${count} ${unit}${count === 1 ? '' : 's'}`;

export function durationText(seconds: number): string {
    if (seconds > 0 && seconds % 86_400 === 0) return plural(seconds / 86_400, 'day');
    if (seconds > 0 && seconds % 3_600 === 0) return plural(seconds / 3_600, 'hour');
    if (seconds > 0 && seconds % 60 === 0) return plural(seconds / 60, 'minute');
    return plural(seconds, 'second');
}

function bytesText(bytes: number): string {
    const units = ['bytes', 'KB', 'MB', 'GB', 'TB'];
    const power = bytes > 0 ? Math.min(units.length - 1, Math.floor(Math.log2(bytes) / 10)) : 0;
    return `${Number((bytes / 1024 ** power).toFixed(1))} ${units[power]}`;
}

/** Docker's `512m` or `1g`. */
function memoryText(value: string): string {
    const match = /^(\d+(?:\.\d+)?)\s*([kmg])i?b?$/i.exec(value);
    return match ? `${match[1]} ${match[2].toUpperCase()}B` : value;
}

export function colorName(hex: string): string {
    const [r, g, b] = [1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16) / 255);
    const max = Math.max(r, g, b);
    const min = Math.min(r, g, b);
    const light = (max + min) / 2;
    if (light < 0.08) return 'Black';
    if (light > 0.95) return 'White';
    if (max === min || (max - min) / (1 - Math.abs(2 * light - 1)) < 0.25) return 'Gray';
    const sector =
        max === r ? (g - b) / (max - min) : max === g ? (b - r) / (max - min) + 2 : (r - g) / (max - min) + 4;
    const hue = (sector * 60 + 360) % 360;
    const names: [number, string][] = [
        [15, 'Red'],
        [42, 'Orange'],
        [65, 'Yellow'],
        [90, 'Lime'],
        [165, 'Green'],
        [200, 'Teal'],
        [230, 'Blue'],
        [255, 'Indigo'],
        [290, 'Purple'],
        [345, 'Pink'],
    ];
    return names.find(([end]) => hue < end)?.[1] ?? 'Red';
}

/** Swarm times are in nanoseconds, like Docker's; the service's own columns are in seconds. */
const NANOSECONDS = new Set(['Delay', 'Monitor', 'Window', 'Interval', 'Timeout', 'StartPeriod']);
const SECONDS = new Set(['healthcheck_interval', 'healthcheck_timeout', 'stop_grace_period']);

function scalar(key: string, value: unknown): AuditValue {
    if (typeof value === 'boolean') return { text: value ? 'Yes' : 'No' };
    const number = typeof value === 'number' ? value : null;
    if (number !== null) {
        if (NANOSECONDS.has(key) || (key === 'stop_grace_period' && number >= 1e8)) {
            return { text: durationText(number / 1e9) };
        }
        if (SECONDS.has(key)) return { text: durationText(number) };
        // Cloudflare spells an automatic TTL as 1.
        if (key === 'ttl') return { text: number === 1 ? 'Automatic' : durationText(number) };
        if (key === 'drop_archive_size' || key === 'MemoryBytes') return { text: bytesText(number) };
        if (key === 'NanoCPUs') return { text: plural(number / 1e9, 'core') };
        if (key === 'MaxFailureRatio') return { text: `${Number((number * 100).toFixed(2))}%` };
        return { text: String(number) };
    }
    const text = String(value);
    if (key === 'color' && /^#[0-9a-f]{6}$/i.test(text)) return { text: colorName(text), color: text };
    if (key === 'cpu_limit' || key === 'cpu_reservation') {
        return { text: Number(text) > 0 ? plural(Number(text), 'core') : text };
    }
    if (key === 'memory_limit' || key === 'memory_reservation') return { text: memoryText(text) };
    if (key === 'cron_expression' || key === 'schedule') {
        // No timezone is recorded with the change, so none is claimed.
        return { text: describeCron(text, '')?.trim() ?? text };
    }
    if (key.endsWith('_at') && !Number.isNaN(Date.parse(text))) {
        return { text: new Date(text).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' }) };
    }
    return { text: ENUMS.has(key) ? enumName(text) : text };
}

const isObject = (value: unknown): value is Record<string, unknown> =>
    typeof value === 'object' && value !== null && !Array.isArray(value);

const isEmpty = (value: unknown) =>
    value === null || value === undefined || value === '' || (Array.isArray(value) && value.length === 0);

/** `MaxReplicas`, as Docker writes it, reads "Max replicas". Names people typed stay as they are. */
function keyLabel(key: string): string {
    if (LABELS[key]) return LABELS[key];
    if (/^([A-Z][a-z0-9]+)+$/.test(key)) {
        return detailLabel(key.replace(/(?<!^)[A-Z]/g, '_$&').toLowerCase());
    }
    return detailLabel(key);
}

function valueOf(key: string, value: unknown): AuditValue {
    if (Array.isArray(value)) {
        const items = value.map((item) =>
            isObject(item)
                ? Object.entries(item)
                      .map(([name, inner]) => `${keyLabel(name)} ${valueOf(name, inner).text}`)
                      .join(', ')
                : scalar(key, item).text,
        );
        return { text: items.join(value.some(isObject) ? '; ' : ', ') };
    }
    if (isObject(value)) {
        return {
            text: Object.entries(value)
                .map(([name, inner]) => `${keyLabel(name)} ${valueOf(name, inner).text}`)
                .join(', '),
        };
    }
    return scalar(key, value);
}

/** The settings inside a value, by path. A setting that is only present, as `Global: {}`, is on. */
function leaves(value: unknown, path: string[] = []): [string[], unknown][] {
    if (isEmpty(value)) return [];
    if (!isObject(value)) return [[path, value]];
    const entries = Object.entries(value);
    if (entries.length === 0) return [[path, true]];
    return entries.flatMap(([key, inner]) => leaves(inner, [...path, key]));
}

function row(label: string, key: string, before: unknown, after: unknown): AuditChangeRow {
    if (typeof after === 'boolean' && (typeof before === 'boolean' || isEmpty(before))) {
        return { label, kind: after ? 'on' : 'off' };
    }
    if (typeof before === 'boolean' && isEmpty(after)) return { label, kind: 'off' };
    if (isEmpty(after)) return { label, kind: 'removed', old: valueOf(key, before) };
    if (isEmpty(before)) return { label, kind: 'added', new: valueOf(key, after) };
    const old = valueOf(key, before);
    const next = valueOf(key, after);
    // Two shades of one color share a name, so the codes are what tells them apart.
    if (old.color && next.color && old.text === next.text) {
        old.text += ` ${old.color}`;
        next.text += ` ${next.color}`;
    }
    return { label, kind: 'changed', old, new: next };
}

/** What an event changed, one row per setting. Column suffixes such as `server_id` are left out. */
export function auditChangeRows(changes: AuditChange[]): AuditChangeRow[] {
    return changes.flatMap((change) => {
        const field = change.field.replace(/_(id|encrypted|hash)$/, '');
        const label = LABELS[field] ?? detailLabel(field);
        if (change.kind === 'withheld') return [{ label, kind: 'hidden' as const }];
        const { old, new: next } = change;
        if (!isObject(old) && !isObject(next)) return [row(label, field, old, next)];

        // A settings section is compared setting by setting, so only what moved is shown.
        const before = new Map(leaves(old).map(([path, value]) => [path.join('.'), value]));
        const after = new Map(leaves(next).map(([path, value]) => [path.join('.'), value]));
        return [...new Set([...before.keys(), ...after.keys()])]
            .filter((path) => JSON.stringify(before.get(path)) !== JSON.stringify(after.get(path)))
            .map((path) => {
                const keys = path ? path.split('.') : [];
                return row(
                    [label, ...keys.map(keyLabel)].join(' › '),
                    keys.at(-1) ?? field,
                    before.get(path),
                    after.get(path),
                );
            });
    });
}
