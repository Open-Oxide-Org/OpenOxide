import { describe, expect, it } from 'vite-plus/test';
import { formatTimerTime, matching, needsAcknowledgement, refused, type Unit } from './systemd';

const unit = (name: string, protection: Unit['protection'] = null): Unit => ({
    name,
    description: 'A unit',
    active_state: 'active',
    sub_state: 'running',
    enable_state: 'enabled',
    memory_bytes: null,
    restarts: 0,
    uptime_seconds: 1,
    protection,
});

describe('critical units', () => {
    it('are never stopped or disabled, and restart only once acknowledged', () => {
        const ssh = unit('sshd.service', 'ssh');
        expect(refused(ssh, 'stop')).toBe(true);
        expect(refused(ssh, 'disable')).toBe(true);
        expect(refused(ssh, 'restart')).toBe(false);
        expect(needsAcknowledgement(ssh, 'restart')).toBe(true);
    });

    it('leaves other units alone', () => {
        const nginx = unit('nginx.service');
        expect(refused(nginx, 'stop')).toBe(false);
        expect(needsAcknowledgement(nginx, 'restart')).toBe(false);
    });
});

describe('listing', () => {
    it('searches name and description', () => {
        expect(matching([unit('nginx.service'), unit('redis.service')], 'ngi')).toHaveLength(1);
    });

    it('keeps the printed time of an older host', () => {
        expect(formatTimerTime({ kind: 'printed', value: '2026-12-30 00:00:00 UTC' })).toBe('2026-12-30 00:00:00 UTC');
        expect(formatTimerTime(null)).toBe('—');
    });
});
