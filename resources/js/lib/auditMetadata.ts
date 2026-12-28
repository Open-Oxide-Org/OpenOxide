import { describeCron } from './cron';

export interface AuditFact {
    label: string;
    value: string;
    /** Set in the code font: addresses, commands and other text a person may paste elsewhere. */
    code?: boolean;
    warning?: boolean;
}

/** One entry of an event's `changes`; a withheld field may hold a secret, so only its name is kept. */
export type AuditChange =
    | { kind: 'recorded'; field: string; old: unknown; new: unknown }
    | { kind: 'withheld'; field: string };

export type AuditOutcome = 'succeeded' | 'failed' | 'cancelled' | 'queued' | 'running' | 'waiting';

export interface AuditStory {
    outcome: AuditOutcome | null;
    facts: AuditFact[];
}

const OUTCOMES: readonly string[] = [
    'succeeded',
    'failed',
    'cancelled',
    'queued',
    'running',
    'waiting',
] satisfies AuditOutcome[];

/** Actions whose recorded text is one bare value, and what that value is. */
const SINGLE_VALUES: Record<string, { label: string; code?: boolean }> = {
    'server.created': { label: 'Address', code: true },
    'server.updated': { label: 'Connection', code: true },
    'server.command': { label: 'Command', code: true },
    'server.firewall_enabled': { label: 'Change' },
    'server.firewall_disabled': { label: 'Change' },
    'server.firewall_rule_added': { label: 'Rule', code: true },
    'server.firewall_rule_deleted': { label: 'Rule', code: true },
    'server.packages_refreshed': { label: 'Run' },
    'server.packages_upgraded': { label: 'Run' },
    'server.package_installed': { label: 'Package', code: true },
    'server.package_removed': { label: 'Package', code: true },
    'server.docker_container_started': { label: 'Container', code: true },
    'server.docker_container_stopped': { label: 'Container', code: true },
    'server.docker_container_restarted': { label: 'Container', code: true },
    'server.docker_container_paused': { label: 'Container', code: true },
    'server.docker_container_unpaused': { label: 'Container', code: true },
    'server.docker_container_killed': { label: 'Container', code: true },
    'server.docker_container_removed': { label: 'Container', code: true },
    'server.docker_terminal_opened': { label: 'Container', code: true },
    'git_provider.connected': { label: 'Provider' },
    'server.docker_image_pulled': { label: 'Image', code: true },
    'server.docker_image_removed': { label: 'Image', code: true },
    'server.docker_images_pruned': { label: 'Images', code: true },
    'server.docker_volume_created': { label: 'Volume', code: true },
    'server.docker_volume_removed': { label: 'Volume', code: true },
    'server.docker_volumes_pruned': { label: 'Volumes', code: true },
    'server.docker_network_created': { label: 'Network', code: true },
    'server.docker_network_removed': { label: 'Network', code: true },
    'server.docker_network_connected': { label: 'Network', code: true },
    'server.docker_network_disconnected': { label: 'Network', code: true },
    'server.docker_networks_pruned': { label: 'Networks', code: true },
    'server.cleanup_run': { label: 'Cleanup' },
    'service.domain_added': { label: 'Domain', code: true },
    'service.mount_added': { label: 'Mount path', code: true },
    'service.patch_added': { label: 'File path', code: true },
    'service.redirect_added': { label: 'Redirect pattern', code: true },
    'service.backup_created': { label: 'Backup' },
    'service.security_added': { label: 'Username' },
    'service.security_updated': { label: 'Username' },
    'service.security_deleted': { label: 'Username' },
};

/** Texts the panel composes itself, taken apart again into the values they carry. */
const SENTENCES: { actions: RegExp; pattern: RegExp; facts: (match: RegExpExecArray) => AuditFact[] }[] = [
    {
        actions: /^deployment\./,
        pattern: /^Deployment #(\d+)$/,
        facts: ([, id]) => [{ label: 'Deployment', value: `#${id}` }],
    },
    {
        actions: /^deployment\.rolled_back$/,
        pattern: /^Deployment #(\d+) rolls back to #(\d+)$/,
        facts: ([, id, source]) => [
            { label: 'Rolled back to', value: `Deployment #${source}` },
            { label: 'New deployment', value: `#${id}` },
        ],
    },
    {
        actions: /^(deployment\.deleted|service\.deployments_cleared)$/,
        pattern: /^(\d+) deleted, (\d+) active kept$/,
        facts: ([, deleted, kept]) => [
            { label: 'Deployments deleted', value: deleted },
            { label: 'Active deployments kept', value: kept },
        ],
    },
    {
        actions: /^server\.setup$/,
        pattern: /^Docker version (.+)$/,
        facts: ([, version]) => [{ label: 'Docker version', value: version }],
    },
    {
        // Recorded on every profile save, so it does not prove the address changed.
        actions: /^account\.profile_updated$/,
        pattern: /^Updated profile email to (.+)$/,
        facts: ([, email]) => [{ label: 'Profile email', value: email }],
    },
    {
        actions: /^notification\.channel_created$/,
        pattern: /^Created (\S+) notification channel$/,
        facts: ([, kind]) => [{ label: 'Channel type', value: kind === 'smtp' ? 'SMTP' : detailLabel(kind) }],
    },
    {
        actions: /^service\.port_added$/,
        pattern: /^(\d+):(\d+)$/,
        facts: ([, published, target]) => [
            { label: 'Published port', value: published },
            { label: 'Container port', value: target },
        ],
    },
];

const FIELD_LABELS: Record<string, string> = {
    force: 'Forced',
    server_id: 'Server ID',
    service_id: 'Service ID',
    ttl: 'TTL',
    'swarm_node.outcome': 'Swarm node',
    'swarm_node.reason': 'Reason',
    unassigned_services: 'Services left without a server',
};

const SWARM_NODE_OUTCOMES: Record<string, string> = {
    not_member: 'Was not in a swarm',
    kept: 'Left in the swarm',
    removed: 'Removed from the swarm',
    failed: 'Could not be removed',
};

function detailText(value: unknown): string {
    if (value === null || value === undefined || value === '') return '—';
    if (typeof value === 'boolean') return value ? 'Yes' : 'No';
    return typeof value === 'string' ? value : JSON.stringify(value);
}

/** `unassigned_services` reads as "Unassigned services"; keys such as `NODE_ENV` stay as written. */
export function detailLabel(key: string): string {
    if (!/^[a-z][a-z0-9_]*$/.test(key)) return key;
    return key.replace(/_/g, ' ').replace(/^./, (c) => c.toUpperCase());
}

function fieldFact(path: string[], value: unknown): AuditFact {
    const field = path.join('.');
    const text = detailText(value);
    const label = FIELD_LABELS[field] ?? path.map(detailLabel).join(' › ');
    if (field === 'swarm_node.outcome') {
        return { label, value: SWARM_NODE_OUTCOMES[text] ?? text, warning: text === 'failed' };
    }
    return { label, value: text };
}

/** Every value in structured metadata, nested ones included. */
function fieldFacts(value: unknown, path: string[] = []): AuditFact[] {
    // Nothing was left behind, so there is nothing to tell.
    if (path.join('.') === 'unassigned_services' && value === 0) return [];
    if (typeof value !== 'object' || value === null) return [fieldFact(path, value)];
    const isList = Array.isArray(value);
    if (isList && value.every((item) => typeof item !== 'object' || item === null)) {
        return [fieldFact(path, value.map(detailText).join(', '))];
    }
    const entries = Object.entries(value);
    if (entries.length === 0) return path.length > 0 ? [fieldFact(path, null)] : [];
    return entries.flatMap(([key, item]) => fieldFacts(item, [...path, isList ? String(Number(key) + 1) : key]));
}

function textFacts(action: string, text: string): AuditFact[] {
    for (const { actions, pattern, facts } of SENTENCES) {
        const match = actions.test(action) ? pattern.exec(text) : null;
        if (match) return facts(match);
    }
    if (/^schedule\.(created|updated)$/.test(action)) {
        // The event does not say which timezone the schedule used, so none is claimed.
        const runs = describeCron(text, '')?.trim();
        const cron = { label: 'Cron expression', value: text, code: true };
        return runs ? [{ label: 'Runs', value: runs }, cron] : [cron];
    }
    return [{ ...(SINGLE_VALUES[action] ?? { label: 'Note' }), value: text }];
}

/** What an event's metadata tells a person. Text it does not recognise is kept as written. */
export function auditStory(action: string, metadata: string | null): AuditStory {
    if (!metadata) return { outcome: null, facts: [] };
    if (action.endsWith('.executed') && OUTCOMES.includes(metadata)) {
        return { outcome: metadata as AuditOutcome, facts: [] };
    }
    let parsed: unknown = null;
    try {
        parsed = JSON.parse(metadata);
    } catch {
        // Most events record plain text rather than JSON.
    }
    const facts = typeof parsed === 'object' && parsed !== null ? fieldFacts(parsed) : textFacts(action, metadata);
    if (action !== 'environment.variables_updated') return { outcome: null, facts };
    // "Removed: API_KEY" alone does not say what was removed.
    return { outcome: null, facts: facts.map((fact) => ({ ...fact, label: `Variables ${fact.label.toLowerCase()}` })) };
}
