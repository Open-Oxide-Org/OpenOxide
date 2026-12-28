import type { DotTone } from '../components/ui/dot-label';

export type SetupStatus = 'queued' | 'running' | 'succeeded' | 'failed';

export interface SetupSummary {
    id: number;
    status: SetupStatus;
    created_at: string;
    finished_at: string | null;
}

export const SETUP_STATUS: Record<SetupStatus, { label: string; tone: DotTone }> = {
    queued: { label: 'Queued', tone: 'warning' },
    running: { label: 'Running', tone: 'info' },
    succeeded: { label: 'Succeeded', tone: 'success' },
    failed: { label: 'Failed', tone: 'danger' },
};

export const isSettingUp = (setup: { status: SetupStatus } | null | undefined) =>
    setup?.status === 'queued' || setup?.status === 'running';
