export type ProcessScope = 'host' | 'docker' | 'kernel';
export type ProcessState = 'running' | 'sleeping' | 'disk_sleep' | 'stopped' | 'zombie' | 'idle' | 'unknown';
export type Protection = 'init' | 'agent' | 'docker' | 'containerd' | 'systemd' | 'ssh' | 'kernel';

export interface ProcessEntry {
    pid: number;
    ppid: number;
    name: string;
    command: string;
    user: string;
    state: ProcessState;
    /** Percent of one core. */
    cpu_percent: number;
    rss_bytes: number;
    threads: number;
    uptime_seconds: number;
    start_id: number;
    scope: ProcessScope;
    protection: Protection | null;
}

export interface ProcessTable {
    cpu_percent: number;
    cores: number;
    mem_used: number;
    mem_total: number;
    load1: number;
    load5: number;
    load15: number;
    total: number;
    processes: ProcessEntry[];
    /** No CPU share has been measured yet. Absent from older agents, which wait to measure. */
    cpu_pending?: boolean;
}

export type ScopeFilter = 'all' | 'user' | 'docker';
export type ProcessSort = 'cpu' | 'memory' | 'pid' | 'name';

const COMPARE: Record<ProcessSort, (a: ProcessEntry, b: ProcessEntry) => number> = {
    cpu: (a, b) => b.cpu_percent - a.cpu_percent || b.rss_bytes - a.rss_bytes,
    memory: (a, b) => b.rss_bytes - a.rss_bytes || b.cpu_percent - a.cpu_percent,
    pid: (a, b) => a.pid - b.pid,
    name: (a, b) => a.name.localeCompare(b.name) || a.pid - b.pid,
};

/** `user` is what runs on the host itself: neither in a container nor part of the kernel. */
export function visibleProcesses(
    processes: ProcessEntry[],
    search: string,
    scope: ScopeFilter,
    sort: ProcessSort,
): ProcessEntry[] {
    const query = search.trim().toLowerCase();
    return processes
        .filter((process) => scope === 'all' || process.scope === (scope === 'user' ? 'host' : 'docker'))
        .filter(
            (process) =>
                !query ||
                [process.name, process.command, process.user, process.pid].join('\n').toLowerCase().includes(query),
        )
        .sort(COMPARE[sort]);
}

/** How many processes each scope filter shows, before any search. */
export function scopeCounts(processes: ProcessEntry[]): Record<ScopeFilter, number> {
    const within = (scope: ProcessScope) => processes.filter((process) => process.scope === scope).length;
    return { all: processes.length, user: within('host'), docker: within('docker') };
}

/** The command without its program's folder, which would otherwise use up the column. */
export const shortCommand = (command: string): string => command.replace(/^(?:\/[^\s/]+)*\/(?=[^\s/])/, '');

export type Heat = 'normal' | 'warm' | 'hot';

/** A reading as a share of its limit, and how alarming that is. `null` when it is too small to draw. */
export function meter(value: number, limit: number, warm: number, hot: number): { share: number; heat: Heat } | null {
    const share = limit > 0 ? Math.min(100, (value / limit) * 100) : 0;
    if (share < 1) return null;
    return { share, heat: share >= hot ? 'hot' : share >= warm ? 'warm' : 'normal' };
}

export function formatElapsed(seconds: number): string {
    const days = Math.floor(seconds / 86_400);
    const hours = Math.floor((seconds % 86_400) / 3600);
    const minutes = Math.floor((seconds % 3600) / 60);
    if (days) return `${days}d ${hours}h`;
    if (hours) return `${hours}h ${minutes}m`;
    return minutes ? `${minutes}m` : `${seconds}s`;
}

/** What makes a process critical; `init` and `kernel` ones cannot be signalled at all. */
export const PROTECTION_REASONS: Record<Protection, string> = {
    init: 'the init process',
    agent: 'the OpenOxide agent',
    docker: 'the Docker daemon',
    containerd: 'the container runtime',
    systemd: 'part of systemd',
    ssh: 'the SSH server',
    kernel: 'a kernel thread',
};

export type Signal = 'term' | 'kill';

/** Identifies a process rather than its pid, which the host hands out again. */
export const processKey = (process: ProcessEntry): string => `${process.pid}-${process.start_id}`;

export const canSignal = (process: ProcessEntry): boolean =>
    process.pid > 1 && process.protection !== 'init' && process.protection !== 'kernel';

/** The agent goes last: stopping it first would strand the signals after it. */
export function signalOrder(processes: ProcessEntry[]): ProcessEntry[] {
    const last = (process: ProcessEntry) => Number(process.protection === 'agent');
    return [...processes].sort((a, b) => last(a) - last(b));
}

/** The strong warning for stopping any critical process, or `null` when none of them is one. */
export function dangerWarning(processes: ProcessEntry[]): string | null {
    const critical = processes.filter((process) => process.protection);
    if (critical.length === 0) return null;
    const named = critical
        .slice(0, 3)
        .map((process) => `${process.name} (${PROTECTION_REASONS[process.protection as Protection]})`);
    if (critical.length > named.length) named.push(`${critical.length - named.length} more`);
    return `Critical: ${named.join(', ')}. Stopping ${critical.length === 1 ? 'this process' : 'these processes'} may disconnect this server, stop Docker, or take services offline.`;
}

/** One line for a finished run, naming the first failure. */
export function signalSummary(signal: Signal, sent: ProcessEntry[], failures: string[]): string {
    const name = `SIG${signal.toUpperCase()}`;
    if (failures.length === 0) {
        return sent.length === 1
            ? `Sent ${name} to ${sent[0].name} (${sent[0].pid}).`
            : `Sent ${name} to ${sent.length} processes.`;
    }
    if (sent.length === 0 && failures.length === 1) return failures[0];
    return `${sent.length} succeeded, ${failures.length} failed: ${failures[0]}`;
}
