import { useMemo } from 'react';
import { formatBytes } from '../shared/serviceStats';
import {
    formatPercent,
    METRIC_TONES,
    MetricCard,
    type MetricChart,
    MetricGrid,
    percentLabel,
    sizeLabel,
} from '../servers/show/MetricCharts';
import { peakOf, type Reading } from '../servers/show/chartGeometry';
import { CHART_RANGES, trafficTimeline, type Report } from './analyticsFormat';

const compact = new Intl.NumberFormat('en', { notation: 'compact' });
const formatCount = (value: number) => Math.round(value).toLocaleString();
const formatMs = (ms: number) => (ms < 1000 ? `${Math.round(ms)} ms` : `${(ms / 1000).toFixed(2)} s`);
const perMinute = (requests: number, minutes: number) => {
    const rate = requests / minutes;
    return `${rate < 100 ? rate.toFixed(1) : formatCount(rate)} per minute`;
};

/** The byte unit that keeps the axis on round figures. */
function byteUnit(peak: number): number {
    let unit = 1;
    while (peak / unit > 900) unit *= 1024;
    return unit;
}

/** The range's traffic on the Monitoring cards: totals as columns, averages as lines. */
export function AnalyticsTraffic({ report }: { report: Report }) {
    const { series, summary, step_seconds } = report;

    const { timeline, charts, bytes, milliseconds } = useMemo(() => {
        const bytes = byteUnit(Math.max(...series.map((point) => point.bytes_sent)));
        const latencies: Reading[] = series.map((p) => (p.requests ? p.duration_ms / p.requests : null));
        // Slow services are drawn in seconds, so the axis stays on round figures.
        const milliseconds = peakOf(latencies) < 900 ? 1 : 1000;
        return {
            timeline: trafficTimeline(series, step_seconds),
            bytes,
            milliseconds,
            charts: {
                requests: { form: 'columns', values: series.map((point) => point.requests), floor: 4 },
                latency: {
                    form: 'level',
                    values: latencies.map((value) => value && value / milliseconds),
                    capacity: null,
                },
                errors: {
                    form: 'level',
                    values: series.map((p) => (p.requests ? ((p.status_4xx + p.status_5xx) / p.requests) * 100 : null)),
                    capacity: null,
                },
                bandwidth: { form: 'columns', values: series.map((point) => point.bytes_sent / bytes), floor: 1 },
            } satisfies Record<string, MetricChart>,
        };
    }, [series, step_seconds]);

    const range = CHART_RANGES[report.range];
    const shared = { timeline, range, loading: false, empty: `No requests in the last ${range.words}` };
    const at = (slot: number | null) => (slot === null ? summary : series[slot]);
    const minutes = (slot: number | null) => ((slot === null ? series.length : 1) * step_seconds) / 60;

    return (
        <div className="flex flex-col [&_section>div:last-child]:min-h-44">
            <MetricGrid charts={[charts.requests, charts.latency, charts.errors, charts.bandwidth]}>
                <MetricCard
                    {...shared}
                    title="Requests"
                    tone={METRIC_TONES.cpu}
                    chart={charts.requests}
                    reading={[summary.requests]}
                    format={formatCount}
                    label={(value) => compact.format(value)}
                    note={(_, slot) => perMinute(at(slot).requests, minutes(slot))}
                />
                <MetricCard
                    {...shared}
                    title="Avg latency"
                    tone={METRIC_TONES.memory}
                    chart={charts.latency}
                    reading={[summary.avg_latency_ms / milliseconds]}
                    format={(value) => formatMs(value * milliseconds)}
                    label={(value) => `${Number(value.toFixed(2))} ${milliseconds === 1 ? 'ms' : 's'}`}
                    note={() => 'Mean response time at the proxy'}
                />
                <MetricCard
                    {...shared}
                    title="Error rate"
                    tone={{ main: 'text-danger-solid' }}
                    chart={charts.errors}
                    reading={[summary.error_rate * 100]}
                    format={formatPercent}
                    label={percentLabel}
                    note={(_, slot) => {
                        const { requests, status_4xx, status_5xx } = at(slot);
                        return `${formatCount(status_4xx + status_5xx)} of ${formatCount(requests)} answered 4xx or 5xx`;
                    }}
                />
                <MetricCard
                    {...shared}
                    title="Bandwidth"
                    tone={METRIC_TONES.disk}
                    chart={charts.bandwidth}
                    reading={[summary.bytes_sent / bytes]}
                    format={(value) => formatBytes(Math.round(value * bytes))}
                    label={(value) => sizeLabel(value * bytes)}
                    note={(_, slot) => {
                        const { requests, bytes_sent } = at(slot);
                        return requests ? `${formatBytes(Math.round(bytes_sent / requests))} per response` : undefined;
                    }}
                />
            </MetricGrid>
        </div>
    );
}
