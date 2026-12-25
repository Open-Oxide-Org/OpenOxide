import { describe, expect, it } from 'vite-plus/test';
import { auditChangeRows, colorName, durationText } from './auditChanges';

const rows = (field: string, old: unknown, next: unknown) =>
    auditChangeRows([{ kind: 'recorded', field, old, new: next }]);

describe('colors', () => {
    it('are named and keep their code for the swatch', () => {
        expect(rows('color', '#22c55e', '#3b82f6')).toEqual([
            {
                label: 'Color',
                kind: 'changed',
                old: { text: 'Green', color: '#22c55e' },
                new: { text: 'Blue', color: '#3b82f6' },
            },
        ]);
        expect(['#ef4444', '#f59e0b', '#a855f7', '#ec4899', '#6b7280', '#000000'].map(colorName)).toEqual([
            'Red',
            'Orange',
            'Purple',
            'Pink',
            'Gray',
            'Black',
        ]);
    });

    it('show their codes when the names are the same', () => {
        expect(rows('color', '#3b82f6', '#2563eb')[0]).toMatchObject({
            old: { text: 'Blue #3b82f6' },
            new: { text: 'Blue #2563eb' },
        });
    });
});

describe('kinds of change', () => {
    it('says a value was added or removed instead of pointing at a dash', () => {
        expect(rows('description', null, 'audit check')).toEqual([
            { label: 'Description', kind: 'added', new: { text: 'audit check' } },
        ]);
        expect(rows('description', 'audit check', null)).toEqual([
            { label: 'Description', kind: 'removed', old: { text: 'audit check' } },
        ]);
        expect(rows('tags', ['api'], [])).toMatchObject([{ kind: 'removed', old: { text: 'api' } }]);
    });

    it('turns yes/no settings on and off', () => {
        expect(rows('auto_deploy', false, true)).toEqual([{ label: 'Auto deploy', kind: 'on' }]);
        expect(rows('https', true, false)).toEqual([{ label: 'HTTPS', kind: 'off' }]);
    });

    it('names a withheld field without values', () => {
        expect(auditChangeRows([{ kind: 'withheld', field: 'env_vars_encrypted' }])).toEqual([
            { label: 'Environment variables', kind: 'hidden' },
        ]);
    });
});

describe('values', () => {
    it.each([
        ['server_id', 'web-1', 'web-2', 'Server', 'web-1', 'web-2'],
        ['deploy_mode', 'standalone', 'swarm', 'Deploy mode', 'Standalone', 'Swarm'],
        ['certificate_type', 'none', 'letsencrypt', 'Certificate type', 'None', "Let's Encrypt"],
        ['proxy_mode', 'container', 'swarm_service', 'Proxy mode', 'Container', 'Swarm service'],
        ['restart_policy', 'no', 'unless-stopped', 'Restart policy', 'No', 'Unless stopped'],
        ['memory_limit', '512m', '1g', 'Memory limit', '512 MB', '1 GB'],
        ['cpu_limit', '0.5', '1', 'CPU limit', '0.5 cores', '1 core'],
        ['healthcheck_interval', 30, 120, 'Healthcheck interval', '30 seconds', '2 minutes'],
        ['drop_archive_size', 2048, 1_572_864, 'Archive size', '2 KB', '1.5 MB'],
        ['ttl', 1, 3600, 'TTL', 'Automatic', '1 hour'],
        ['cron_expression', '0 4 * * *', '1-7 4 * * *', 'Schedule', 'Daily at 04:00', '1-7 4 * * *'],
        ['name', 'no', 'swarm_service', 'Name', 'no', 'swarm_service'],
    ])('reads %s in words', (field, old, next, label, from, to) => {
        expect(rows(field, old, next)).toMatchObject([{ label, old: { text: from }, new: { text: to } }]);
    });

    it('lists the parts of a record list', () => {
        expect(rows('targets', ['images'], ['images', 'build_cache'])).toMatchObject([
            { old: { text: 'Images' }, new: { text: 'Images, Build cache' } },
        ]);
    });
});

describe('swarm settings', () => {
    it('shows only the settings that moved, never JSON', () => {
        expect(
            rows(
                'update_config',
                { Parallelism: 1, Delay: 5_000_000_000 },
                { Parallelism: 1, Delay: 10_000_000_000, FailureAction: 'rollback' },
            ),
        ).toEqual([
            {
                label: 'Update config › Delay',
                kind: 'changed',
                old: { text: '5 seconds' },
                new: { text: '10 seconds' },
            },
            { label: 'Update config › Failure action', kind: 'added', new: { text: 'Rollback' } },
        ]);
    });

    it('reads a mode that is only present as turned on', () => {
        expect(rows('mode', { Replicated: { Replicas: 2 } }, { Global: {} })).toEqual([
            { label: 'Mode › Replicated › Replicas', kind: 'removed', old: { text: '2' } },
            { label: 'Mode › Global', kind: 'on' },
        ]);
    });

    it('spells out units and lists of records', () => {
        expect(rows('resources', null, { Limits: { MemoryBytes: 536_870_912, NanoCPUs: 500_000_000 } })).toMatchObject([
            { label: 'Resources › Limits › Memory', new: { text: '512 MB' } },
            { label: 'Resources › Limits › CPU', new: { text: '0.5 cores' } },
        ]);
        expect(rows('networks', null, [{ Target: 'web', Aliases: ['a', 'b'] }])).toMatchObject([
            { new: { text: 'Target web, Aliases a, b' } },
        ]);
    });

    it('takes a large grace period as nanoseconds and a small one as seconds', () => {
        expect(rows('stop_grace_period', 10, 30_000_000_000)).toMatchObject([
            { old: { text: '10 seconds' }, new: { text: '30 seconds' } },
        ]);
        expect(durationText(1)).toBe('1 second');
    });
});
