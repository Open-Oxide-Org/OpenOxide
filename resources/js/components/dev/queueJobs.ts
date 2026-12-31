import { Layers, type LucideIcon, Rocket, Workflow } from 'lucide-react';
import type { DotTone } from '../ui/dot-label';

export interface Depth {
    queue: string;
    pending: number;
    delayed: number;
    reserved: number;
}

export interface Job {
    id: string;
    queue: string;
    job: string;
    /** Absent for a failed job. */
    attempts: number | null;
    running: boolean;
    /** Unix seconds: when it was queued, or when it failed. */
    at: number;
    /** Field names and types; the server holds back the text. */
    data: unknown;
    /** The error's size: its text can quote secrets, so the server holds it back. */
    errorBytes: number | null;
    test: boolean;
}

export interface Snapshot {
    depths: Depth[];
    jobs: Job[];
    failed: Job[];
}

export type JobState = 'pending' | 'running' | 'retrying' | 'failed';

/** One look per state, shared by the filter, the tables and the drawer. */
export const JOB_STATES: Record<JobState, { label: string; tone: DotTone; hint: string }> = {
    pending: { label: 'Pending', tone: 'muted', hint: 'Waiting for a worker' },
    running: { label: 'Running', tone: 'info', hint: 'A worker has it' },
    retrying: { label: 'Retrying', tone: 'warning', hint: 'Tried before and waiting for another attempt' },
    failed: { label: 'Failed', tone: 'danger', hint: 'Out of attempts' },
};

export function jobState(job: Job): JobState {
    if (job.errorBytes !== null) return 'failed';
    if (job.running) return 'running';
    return job.attempts ? 'retrying' : 'pending';
}

const QUEUE_LOOKS: Record<string, { icon: LucideIcon; color: string }> = {
    default: { icon: Layers, color: 'text-violet-700 dark:text-violet-400' },
    deploys: { icon: Rocket, color: 'text-sky-700 dark:text-sky-400' },
    workflows: { icon: Workflow, color: 'text-fuchsia-700 dark:text-fuchsia-400' },
};

/** A queue's own icon, so its colour is never read as a status. */
export const queueLook = (queue: string) => QUEUE_LOOKS[queue] ?? { icon: Layers, color: 'text-muted-foreground' };

/** The server a job was given, when its data names one. */
export const serverId = (data: unknown): number | null =>
    typeof data === 'object' && data !== null && 'server_id' in data && typeof data.server_id === 'number'
        ? data.server_id
        : null;

export const fullTime = (seconds: number) => new Date(seconds * 1000).toLocaleString();

export function age(seconds: number): string {
    const passed = Math.max(0, Math.floor(Date.now() / 1000 - seconds));
    if (passed < 60) return `${passed}s ago`;
    if (passed < 3600) return `${Math.floor(passed / 60)}m ago`;
    if (passed < 86_400) return `${Math.floor(passed / 3600)}h ago`;
    return `${Math.floor(passed / 86_400)}d ago`;
}
