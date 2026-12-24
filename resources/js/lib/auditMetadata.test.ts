import { describe, expect, it } from 'vite-plus/test';
import { auditStory } from './auditMetadata';

const pairs = (action: string, metadata: unknown) =>
    auditStory(action, typeof metadata === 'string' ? metadata : JSON.stringify(metadata)).facts.map(
        ({ label, value }) => [label, value],
    );

describe('recorded text', () => {
    it.each([
        ['deployment.triggered', 'Deployment #226', [['Deployment', '#226']]],
        [
            'deployment.rolled_back',
            'Deployment #74 rolls back to #70',
            [
                ['Rolled back to', 'Deployment #70'],
                ['New deployment', '#74'],
            ],
        ],
        [
            'deployment.deleted',
            '14 deleted, 0 active kept',
            [
                ['Deployments deleted', '14'],
                ['Active deployments kept', '0'],
            ],
        ],
        ['server.created', '192.168.122.82', [['Address', '192.168.122.82']]],
        ['server.setup', 'Docker version 29.9.3, build 1.fc45', [['Docker version', '29.9.3, build 1.fc45']]],
        ['notification.channel_created', 'Created smtp notification channel', [['Channel type', 'SMTP']]],
        [
            'service.port_added',
            '8080:80',
            [
                ['Published port', '8080'],
                ['Container port', '80'],
            ],
        ],
    ])('takes %s apart into its values', (action, text, facts) => {
        expect(pairs(action, text)).toEqual(facts);
    });

    it('explains a schedule and keeps its expression', () => {
        expect(pairs('schedule.updated', '0 4 * * *')).toEqual([
            ['Runs', 'Daily at 04:00'],
            ['Cron expression', '0 4 * * *'],
        ]);
        expect(pairs('schedule.updated', '1-7 4 * * *')).toEqual([['Cron expression', '1-7 4 * * *']]);
    });

    it('keeps text it does not recognise as written', () => {
        expect(pairs('deployment.triggered', 'Something new')).toEqual([['Note', 'Something new']]);
    });
});

describe('outcome', () => {
    it('comes from finished runs only', () => {
        expect(auditStory('schedule.executed', 'failed')).toEqual({ outcome: 'failed', facts: [] });
        expect(auditStory('workflow.executed', 'cancelled').outcome).toBe('cancelled');
        expect(auditStory('service.backup_created', 'failed')).toMatchObject({
            outcome: null,
            facts: [{ label: 'Backup', value: 'failed' }],
        });
    });

    it('is absent, like the facts, when nothing was recorded', () => {
        expect(auditStory('service.updated', null)).toEqual({ outcome: null, facts: [] });
    });
});

describe('structured metadata', () => {
    it('explains a forced server removal', () => {
        const metadata = {
            force: true,
            swarm_node: { outcome: 'failed', reason: 'No online manager.' },
            unassigned_services: 2,
        };
        expect(pairs('server.deleted', metadata)).toEqual([
            ['Forced', 'Yes'],
            ['Swarm node', 'Could not be removed'],
            ['Reason', 'No online manager.'],
            ['Services left without a server', '2'],
        ]);
    });

    it('says nothing about services when none were left behind', () => {
        expect(pairs('server.deleted', { force: true, unassigned_services: 0 })).toEqual([['Forced', 'Yes']]);
    });

    it('lists unknown fields by path and leaves other key styles as written', () => {
        expect(pairs('x.y', { env: { NODE_ENV: 'test' }, tags: ['a', 'b'], ports: [{ host: 80 }] })).toEqual([
            ['Env › NODE_ENV', 'test'],
            ['Tags', 'a, b'],
            ['Ports › 1 › Host', '80'],
        ]);
    });

    it('shows a dash for empty values but keeps false and zero', () => {
        const values = pairs('x.y', { a: null, b: '', c: {}, d: [], e: false, f: 0 }).map(([, value]) => value);
        expect(values).toEqual(['—', '—', '—', '—', 'No', '0']);
    });

    it('leaves masked secrets masked', () => {
        expect(pairs('x.y', { token: '********' })).toEqual([['Token', '********']]);
    });
});

describe('environment variable edits', () => {
    it('lists the key names that were added, removed and changed', () => {
        expect(pairs('environment.variables_updated', { added: ['A', 'B'], changed: ['C'] })).toEqual([
            ['Variables added', 'A, B'],
            ['Variables changed', 'C'],
        ]);
    });
});
