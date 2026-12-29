import { describe, expect, test } from 'vite-plus/test';
import {
    canSignal,
    dangerWarning,
    formatElapsed,
    meter,
    type ProcessEntry,
    processKey,
    scopeCounts,
    shortCommand,
    signalOrder,
    signalSummary,
    visibleProcesses,
} from './processes';

const entry = (pid: number, over: Partial<ProcessEntry>): ProcessEntry => ({
    pid,
    ppid: 1,
    name: `p${pid}`,
    command: `p${pid}`,
    user: 'root',
    state: 'sleeping',
    cpu_percent: 0,
    rss_bytes: 0,
    threads: 1,
    uptime_seconds: 1,
    start_id: 1,
    scope: 'host',
    protection: null,
    ...over,
});

const processes = [
    entry(10, { name: 'nginx', cpu_percent: 5, user: 'www-data' }),
    entry(20, { name: 'redis', rss_bytes: 900, scope: 'docker', command: 'redis-server *:6379' }),
    entry(30, { name: 'kworker', cpu_percent: 9, scope: 'kernel' }),
];
const pids = (list: ProcessEntry[]) => list.map((process) => process.pid);

describe('visibleProcesses', () => {
    test('sorts by the chosen column', () => {
        expect(pids(visibleProcesses(processes, '', 'all', 'cpu'))).toEqual([30, 10, 20]);
        expect(pids(visibleProcesses(processes, '', 'all', 'memory'))).toEqual([20, 30, 10]);
        expect(pids(visibleProcesses(processes, '', 'all', 'name'))).toEqual([30, 10, 20]);
        expect(pids(visibleProcesses(processes, '', 'all', 'pid'))).toEqual([10, 20, 30]);
    });

    test('filters by where a process runs', () => {
        expect(pids(visibleProcesses(processes, '', 'user', 'pid'))).toEqual([10]);
        expect(pids(visibleProcesses(processes, '', 'docker', 'pid'))).toEqual([20]);
    });

    test('searches name, command, user and pid', () => {
        for (const [query, pid] of [
            ['NGINX', 10],
            ['6379', 20],
            ['www-data', 10],
            ['30', 30],
        ] as const) {
            expect(pids(visibleProcesses(processes, query, 'all', 'pid'))).toEqual([pid]);
        }
    });
});

describe('reading a row', () => {
    test('counts each scope, with kernel threads only under all', () => {
        expect(scopeCounts(processes)).toEqual({ all: 3, user: 1, docker: 1 });
    });

    test('drops only the folder of the program itself', () => {
        expect(shortCommand('/usr/bin/dockerd -H fd://')).toBe('dockerd -H fd://');
        expect(shortCommand('/init')).toBe('init');
        expect(shortCommand('python /srv/app/run.py')).toBe('python /srv/app/run.py');
        expect(shortCommand('[kthreadd]')).toBe('[kthreadd]');
    });

    test('meters a reading against its limit', () => {
        expect(meter(0.1, 100, 50, 90)).toBeNull();
        expect(meter(5, 0, 50, 90)).toBeNull();
        expect(meter(20, 100, 50, 90)).toEqual({ share: 20, heat: 'normal' });
        expect(meter(50, 100, 50, 90)).toEqual({ share: 50, heat: 'warm' });
        expect(meter(340, 100, 50, 90)).toEqual({ share: 100, heat: 'hot' });
    });

    test('shows the two largest units of an uptime', () => {
        expect([5, 65, 3_700, 90_000].map(formatElapsed)).toEqual(['5s', '1m', '1h 1m', '1d 1h']);
    });
});

describe('signalling', () => {
    const node = entry(40, { name: 'node' });
    const docker = entry(41, { name: 'dockerd', protection: 'docker' });
    const agent = entry(42, { name: 'openoxide-host', protection: 'agent' });

    test('only init and kernel threads cannot be signalled', () => {
        expect([node, docker, agent].every(canSignal)).toBe(true);
        expect(canSignal(entry(1, { protection: 'init' }))).toBe(false);
        expect(canSignal(entry(2, { protection: 'kernel' }))).toBe(false);
    });

    test('a reused pid is a different selection', () => {
        expect(processKey(entry(40, { start_id: 2 }))).not.toBe(processKey(node));
    });

    test('signals the agent last', () => {
        expect(pids(signalOrder([agent, node, docker]))).toEqual([40, 41, 42]);
    });

    test('warns only when a critical process is among them', () => {
        expect(dangerWarning([node])).toBeNull();
        expect(dangerWarning([node, docker])).toContain('dockerd (the Docker daemon). Stopping this process may');
        expect(dangerWarning([docker, agent])).toContain('Stopping these processes');
    });

    test('counts what worked and what failed', () => {
        expect(signalSummary('term', [node], [])).toBe('Sent SIGTERM to node (40).');
        expect(signalSummary('kill', [node, docker], [])).toBe('Sent SIGKILL to 2 processes.');
        expect(signalSummary('kill', [node], ['Gone.'])).toBe('1 succeeded, 1 failed: Gone.');
        expect(signalSummary('kill', [], ['Gone.'])).toBe('Gone.');
    });
});
