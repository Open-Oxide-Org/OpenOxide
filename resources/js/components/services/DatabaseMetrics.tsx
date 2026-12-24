import { Database } from 'lucide-react';
import { useMemo, useState } from 'react';
import { layoutTimeline, slotMeans, slotPeaks } from '../servers/show/chartGeometry';
import {
    formatPercent,
    formatSize,
    METRIC_TONES,
    MetricCard,
    type MetricChart,
    MetricGrid,
    percentLabel,
    sizeLabel,
} from '../servers/show/MetricCharts';
import { type MonitoringRange, RANGES, RangeSwitcher, useNow } from '../servers/show/MonitoringSection';
import {
    type DatabaseSample,
    type DatabaseSeries,
    DatabaseTabLayout,
    ENGINES,
    useDatabaseSource,
} from './databaseSource';
import type { StudioTargetState } from './DatabaseStudioTab';
import { EmptyState } from './ServiceMonitoringTab';
import type { ServiceDetail } from './types';

type Status = DatabaseSeries['status'];

const PROBLEMS: Partial<Record<Status, string>> = {
    auth_failed: 'The database rejected the password its container was started with.',
    no_credentials: 'The database wants a password its container was not started with.',
    unreachable: 'The server cannot reach this database.',
    unsupported: 'This database cannot be asked for statistics from its server.',
};

const figure = (value: number) =>
    value >= 1_000_000
        ? `${Number((value / 1_000_000).toFixed(1))}M`
        : value >= 10_000
          ? `${Number((value / 1000).toFixed(1))}k`
          : `${Number(value.toFixed(value < 10 ? 2 : value < 100 ? 1 : 0))}`;
const perSecond = (value: number) => `${figure(value)}/s`;

function DatabaseCharts({
    series,
    range,
    loading,
    running,
}: {
    series: DatabaseSeries;
    range: MonitoringRange;
    loading: boolean;
    running: boolean;
}) {
    const engine = ENGINES[series.engine]!;
    const clock = useNow();
    const option = RANGES.find((candidate) => candidate.id === range)!;
    const samples = series.samples;
    // A stopped or unreadable database's last sample is not its current state.
    const latest = running && series.status === 'ok' ? samples[samples.length - 1] : undefined;

    const { timeline, charts } = useMemo(() => {
        const times = samples.map((sample) => Date.parse(sample.recorded_at));
        const timeline = layoutTimeline({
            times,
            recordedUntil: times[times.length - 1] ?? null,
            now: clock,
            span: option.ms,
            period: option.period,
            open: range === '1h',
        });
        // A sample without a figure leaves a gap, never a zero.
        const means = (value: (sample: DatabaseSample) => number | null) => slotMeans(timeline, samples.map(value));
        const peaks = (value: (sample: DatabaseSample) => number | null) =>
            range === '1h' ? undefined : slotPeaks(timeline, samples.map(value));
        return {
            timeline,
            charts: {
                connections: {
                    form: 'columns',
                    values: means((s) => s.connections),
                    peaks: peaks((s) => s.connections_max),
                    floor: 4,
                },
                throughput: {
                    form: 'columns',
                    values: means((s) => s.ops_rate),
                    peaks: peaks((s) => s.ops_max),
                    floor: 1,
                },
                hits: { form: 'columns', values: means((s) => s.hit_ratio), floor: 100, ceiling: 100 },
                size: { form: 'level', values: means((s) => s.size_bytes), capacity: null },
                split: {
                    form: 'flow',
                    values: means((s) => s.read_rate),
                    opposite: means((s) => s.write_rate),
                    labels: ['Read', 'Write'],
                },
            } satisfies Record<string, MetricChart>,
        };
    }, [samples, clock, option, range]);

    const shared = { timeline, range: option, loading, empty: `No samples in the last ${range}` };
    const shown = [
        engine.connections ? charts.connections : null,
        charts.throughput,
        engine.hitRatio ? charts.hits : null,
        charts.size,
        engine.split ? charts.split : null,
    ].filter((chart) => chart !== null);
    const limit = latest?.connection_limit;

    return (
        <MetricGrid charts={shown}>
            {engine.connections && (
                <MetricCard
                    {...shared}
                    title="Connections"
                    tone={METRIC_TONES.cpu}
                    chart={charts.connections}
                    reading={[latest?.connections ?? null]}
                    format={figure}
                    label={figure}
                    note={() =>
                        [limit && `Limit ${figure(limit)}`, engine.connectionsNote].filter(Boolean).join(', ') ||
                        undefined
                    }
                />
            )}
            <MetricCard
                {...shared}
                title={engine.throughput}
                tone={METRIC_TONES.network}
                chart={charts.throughput}
                reading={[latest?.ops_rate ?? null]}
                format={perSecond}
                label={perSecond}
                note={() => 'per second'}
            />
            {engine.hitRatio && (
                <MetricCard
                    {...shared}
                    title={engine.hitRatio}
                    tone={METRIC_TONES.memory}
                    chart={charts.hits}
                    reading={[latest?.hit_ratio ?? null]}
                    format={formatPercent}
                    label={percentLabel}
                    capacity={100}
                    note={(value) => (value === null ? 'No lookups' : undefined)}
                />
            )}
            <MetricCard
                {...shared}
                title={engine.size}
                tone={METRIC_TONES.disk}
                chart={charts.size}
                reading={[latest?.size_bytes ?? null]}
                format={formatSize}
                label={sizeLabel}
            />
            {engine.split && (
                <MetricCard
                    {...shared}
                    title={engine.split.title}
                    tone={METRIC_TONES.disk}
                    chart={charts.split}
                    reading={[latest?.read_rate ?? null, latest?.write_rate ?? null]}
                    format={perSecond}
                    label={perSecond}
                />
            )}
        </MetricGrid>
    );
}

/** One container's database metrics. */
function ContainerMetrics({
    series,
    range,
    current,
    running,
}: {
    series: DatabaseSeries;
    range: MonitoringRange;
    /** `false` while the samples are still those of the previous range. */
    current: boolean;
    running: boolean;
}) {
    const engine = ENGINES[series.engine];
    if (!engine) return null;
    const problem = PROBLEMS[series.status];

    return (
        <section aria-label="Database metrics" className="flex min-w-0 flex-col gap-3">
            {problem && (
                <p role="status" className="text-xs text-warning">
                    {problem}
                </p>
            )}
            {(!problem || series.samples.length > 0) && (
                // Samples of the previous range would be drawn on the wrong time axis.
                <DatabaseCharts
                    key={series.name}
                    series={current ? series : { ...series, samples: [] }}
                    range={range}
                    loading={!current}
                    running={running}
                />
            )}
        </section>
    );
}

export function DatabaseMetricsTab({ service, targets }: { service: ServiceDetail; targets: StudioTargetState[] }) {
    const [range, setRange] = useState<MonitoringRange>('1h');
    const database = useDatabaseSource(service, targets, range);
    const { series, history, running } = database;

    return (
        <DatabaseTabLayout
            service={service}
            database={database}
            title="DB Metrics"
            noun="metrics"
            controls={
                <RangeSwitcher
                    range={range}
                    onChange={setRange}
                    className="h-8 items-center bg-card max-sm:[&_button]:px-2"
                />
            }
        >
            {series && ENGINES[series.engine] ? (
                <ContainerMetrics series={series} range={range} current={history?.range === range} running={running} />
            ) : (
                <EmptyState icon={Database} title="No database metrics yet">
                    One sample a minute is recorded while the database is running.
                </EmptyState>
            )}
        </DatabaseTabLayout>
    );
}
