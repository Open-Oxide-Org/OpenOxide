import { formatBytes } from '../shared/serviceStats';

export interface MetricSample {
    cpu_percent: number;
    mem_used: number;
    mem_total: number;
    disk_used: number;
    disk_total: number;
    load1: number;
    net_rx?: number;
    net_tx?: number;
    /** Recorded history only; pushed readings carry no rates or peaks. */
    net_rx_rate?: number;
    net_tx_rate?: number;
    cpu_max?: number;
    recorded_at: string;
}

export const formatRate = (bytesPerSecond: number | null | undefined) =>
    bytesPerSecond == null ? '—' : `${formatBytes(Math.round(bytesPerSecond))}/s`;

export const percentOf = (used: number, total: number) => (total > 0 ? (used / total) * 100 : null);
