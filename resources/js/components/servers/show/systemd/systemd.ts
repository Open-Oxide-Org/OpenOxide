import type { DotTone } from '../../../ui/dot-label';

export type ActiveState = 'active' | 'reloading' | 'inactive' | 'failed' | 'activating' | 'deactivating' | 'unknown';

export type Protection = 'ssh' | 'agent' | 'panel' | 'docker' | 'network' | 'systemd' | 'message_bus' | 'power';

export type UnitAction = 'start' | 'stop' | 'restart' | 'reload' | 'enable' | 'disable';

export interface Unit {
    name: string;
    description: string;
    active_state: ActiveState;
    sub_state: string;
    enable_state: string;
    memory_bytes: number | null;
    restarts: number | null;
    uptime_seconds: number | null;
    protection: Protection | null;
}

export type TimerTime = { kind: 'epoch'; value: number } | { kind: 'printed'; value: string };

export interface Timer extends Unit {
    activates: string | null;
    next: TimerTime | null;
    last: TimerTime | null;
}

export const STATE_TONES: Record<ActiveState, DotTone> = {
    active: 'success',
    reloading: 'info',
    activating: 'info',
    deactivating: 'warning',
    failed: 'danger',
    inactive: 'muted',
    unknown: 'muted',
};

const PROTECTION_LABELS: Record<Protection, string> = {
    ssh: 'the SSH server',
    agent: 'the OpenOxide agent',
    panel: 'the panel',
    docker: 'Docker',
    network: 'networking or the firewall',
    systemd: 'part of systemd',
    message_bus: 'the system message bus',
    power: 'a power or rescue unit',
};

export const protectionLabel = (protection: Protection) => PROTECTION_LABELS[protection];

/** Mirrors the server's refusals, so the menu does not offer what it will not do. */
export function refused(unit: Unit, action: UnitAction): boolean {
    if (!unit.protection) return false;
    if (action === 'stop' || action === 'disable') return true;
    return unit.protection === 'power' && (action === 'start' || action === 'restart');
}

export const needsAcknowledgement = (unit: Unit, action: UnitAction) =>
    unit.protection !== null && action === 'restart';

export function formatTimerTime(time: TimerTime | null): string {
    if (!time) return '—';
    if (time.kind === 'printed') return time.value;
    return new Date(time.value / 1000).toLocaleString(undefined, {
        month: 'short',
        day: 'numeric',
        hour: '2-digit',
        minute: '2-digit',
    });
}

export function matching<T extends Unit>(units: T[], search: string): T[] {
    const needle = search.trim().toLowerCase();
    if (!needle) return units;
    return units.filter((unit) => `${unit.name} ${unit.description}`.toLowerCase().includes(needle));
}
