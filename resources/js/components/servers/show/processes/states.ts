import type { DotTone } from '../../../ui/dot-label';
import type { ProcessState } from './processes';

export const STATES: Record<ProcessState, { label: string; tone: DotTone }> = {
    running: { label: 'Running', tone: 'success' },
    sleeping: { label: 'Sleeping', tone: 'muted' },
    idle: { label: 'Idle', tone: 'muted' },
    disk_sleep: { label: 'Disk wait', tone: 'warning' },
    stopped: { label: 'Stopped', tone: 'warning' },
    zombie: { label: 'Zombie', tone: 'danger' },
    unknown: { label: 'Unknown', tone: 'muted' },
};
