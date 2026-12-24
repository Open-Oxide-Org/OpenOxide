import { useEffect, useMemo, useState } from 'react';
import { cn } from '../../../lib/utils';
import { SlidingGroup } from '../../ListKit';
import { formatRate, type MetricSample, percentOf } from '../ServerMonitoring';
import { layoutTimeline, slotMeans, slotPeaks } from './chartGeometry';
import {
    formatPercent,
    formatSize,
    METRIC_TONES,
    MetricCard,
    type MetricChart,
    MetricGrid,
    percentLabel,
    rateLabel,
    sizeLabel,
} from './MetricCharts';

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;

/** `period` is what one recorded reading covers, `tick` the time between labels. */
export const RANGES = [
    { id: '1h', words: 'hour', ms: HOUR, period: MINUTE, tick: 10 * MINUTE },
    { id: '12h', words: '12 hours', ms: 12 * HOUR, period: 10 * MINUTE, tick: 2 * HOUR },
    { id: '24h', words: '24 hours', ms: 24 * HOUR, period: 20 * MINUTE, tick: 4 * HOUR },
    { id: '7d', words: '7 days', ms: 168 * HOUR, period: 2 * HOUR, tick: 24 * HOUR },
] as const;

export type RangeOption = (typeof RANGES)[number];
export type MonitoringRange = RangeOption['id'];

const CLOCK_MS = 30_000;

export const exactTime = (at: number) =>
    new Date(at).toLocaleString([], {
        month: 'short',
        day: 'numeric',
        hour: '2-digit',
        minute: '2-digit',
        second: '2-digit',
    });

function formatUptime(seconds: number): string {
    const days = Math.floor(seconds / 86_400);
    const hours = Math.floor((seconds % 86_400) / 3600);
    const minutes = Math.floor((seconds % 3600) / 60);
    if (days) return `${days}d ${hours}h`;
    return hours ? `${hours}h ${minutes}m` : `${minutes}m`;
}

export function useNow(): number {
    const [now, setNow] = useState(() => Date.now());
    useEffect(() => {
        const timer = window.setInterval(() => setNow(Date.now()), CLOCK_MS);
        return () => window.clearInterval(timer);
    }, []);
    return now;
}

export function RangeSwitcher({
    range,
    onChange,
    className,
}: {
    range: MonitoringRange;
    onChange: (range: MonitoringRange) => void;
    className?: string;
}) {
    return (
        <SlidingGroup
            role="group"
            aria-label="Time range"
            activeKey={range}
            className={cn('flex rounded-lg border border-border p-0.5', className)}
        >
            {RANGES.map((option) => (
                <button
                    key={option.id}
                    type="button"
                    aria-pressed={range === option.id}
                    data-active={range === option.id}
                    onClick={() => onChange(option.id)}
                    className={cn(
                        'relative z-10 cursor-pointer rounded-md px-3 py-1 text-xs font-medium tabular-nums transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
                        range === option.id ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
                    )}
                >
                    {option.id}
                </button>
            ))}
        </SlidingGroup>
    );
}

export function MonitoringSection({
    samples,
    cpu,
    memUsed,
    memTotal,
    diskUsed,
    diskTotal,
    uptimeSeconds = null,
    range,
    loading = false,
    available = true,
}: {
    samples: MetricSample[];
    cpu: number | null;
    memUsed: number | null;
    memTotal: number | null;
    diskUsed: number | null;
    diskTotal: number | null;
    uptimeSeconds?: number | null;
    range: MonitoringRange;
    loading?: boolean;
    /** `false` while the server that keeps the history cannot be reached. */
    available?: boolean;
}) {
    const option = RANGES.find((candidate) => candidate.id === range)!;
    const clock = useNow();

    const { timeline, charts, traffic } = useMemo(() => {
        const times = samples.map((sample) => Date.parse(sample.recorded_at));
        // Pushed readings carry no peak; they fill the minute that has not been recorded yet.
        const recorded = samples.findLastIndex((sample) => sample.cpu_max !== undefined);
        const timeline = layoutTimeline({
            times,
            recordedUntil: recorded < 0 ? null : times[recorded],
            now: clock,
            span: option.ms,
            period: option.period,
            open: option.id === '1h',
        });
        const means = (value: (sample: MetricSample) => number | null | undefined) =>
            slotMeans(timeline, samples.map(value));
        // SSH samples never read the counters, so their zero rates are not traffic.
        const rx = (sample: MetricSample) => (sample.net_rx ? sample.net_rx_rate : null);
        const tx = (sample: MetricSample) => (sample.net_tx ? sample.net_tx_rate : null);
        const latest = (rate: typeof rx) => samples.map(rate).findLast((value) => value != null) ?? null;

        return {
            timeline,
            charts: {
                cpu: {
                    form: 'columns',
                    values: means((s) => s.cpu_percent),
                    // One-minute readings are their own peak.
                    peaks:
                        option.id === '1h'
                            ? undefined
                            : slotPeaks(
                                  timeline,
                                  samples.map((s) => s.cpu_max || null),
                              ),
                    floor: 10,
                    ceiling: 100,
                },
                memory: {
                    form: 'level',
                    values: means((s) => (s.mem_total > 0 ? s.mem_used : null)),
                    capacity: memTotal,
                },
                disk: {
                    form: 'level',
                    values: means((s) => (s.disk_total > 0 ? s.disk_used : null)),
                    capacity: diskTotal,
                },
                network: { form: 'flow', values: means(rx), opposite: means(tx), labels: ['RX', 'TX'] },
            } satisfies Record<string, MetricChart>,
            traffic: [latest(rx), latest(tx)] as [number | null, number | null],
        };
    }, [samples, option, clock, memTotal, diskTotal]);

    const shared = {
        timeline,
        range: option,
        loading,
        empty: !available
            ? 'History unavailable while the server is offline'
            : samples.length
              ? `No samples in the last ${range}`
              : 'Waiting for the first sample',
    };
    const shareOf = (total: number | null) => (value: number | null) => {
        if (!total) return undefined;
        const share = value === null ? null : percentOf(value, total);
        return share === null ? `of ${formatSize(total)}` : `${formatPercent(share)} of ${formatSize(total)}`;
    };

    return (
        <div className="flex flex-1 flex-col gap-4">
            {!available && (
                <p role="status" className="text-xs text-warning">
                    The server cannot be reached, so its recorded history is unavailable.
                </p>
            )}

            {uptimeSeconds !== null && (
                <p className="text-xs text-muted-foreground tabular-nums">Uptime {formatUptime(uptimeSeconds)}</p>
            )}

            <MetricGrid charts={[charts.cpu, charts.memory, charts.disk, charts.network]}>
                <MetricCard
                    {...shared}
                    title="CPU"
                    tone={METRIC_TONES.cpu}
                    chart={charts.cpu}
                    reading={[cpu]}
                    format={formatPercent}
                    label={percentLabel}
                    capacity={100}
                    note={(_, slot) => {
                        const peak = slot === null ? null : charts.cpu.peaks?.[slot];
                        return peak == null ? 'of all cores' : `average, peak ${formatPercent(peak)}`;
                    }}
                />
                <MetricCard
                    {...shared}
                    title="Memory"
                    tone={METRIC_TONES.memory}
                    chart={charts.memory}
                    reading={[memUsed]}
                    format={formatSize}
                    label={sizeLabel}
                    capacity={memTotal}
                    note={shareOf(memTotal)}
                />
                <MetricCard
                    {...shared}
                    title="Disk"
                    tone={METRIC_TONES.disk}
                    chart={charts.disk}
                    reading={[diskUsed]}
                    format={formatSize}
                    label={sizeLabel}
                    capacity={diskTotal}
                    note={shareOf(diskTotal)}
                    wide
                />
                <MetricCard
                    {...shared}
                    title="Network"
                    tone={METRIC_TONES.network}
                    chart={charts.network}
                    reading={traffic}
                    format={formatRate}
                    label={rateLabel}
                />
            </MetricGrid>
        </div>
    );
}
