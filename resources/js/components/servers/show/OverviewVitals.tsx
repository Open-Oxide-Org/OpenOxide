import { cn } from '../../../lib/utils';
import { formatRate, type MetricSample, percentOf } from '../ServerMonitoring';
import { layoutTimeline, slotMeans } from './chartGeometry';
import {
    formatPercent,
    formatSize,
    METRIC_TONES,
    type MetricChart,
    MetricCard,
    MetricGrid,
    percentLabel,
    rateLabel,
    sizeLabel,
} from './MetricCharts';
import { type MonitoringRange, RANGES, useNow } from './MonitoringSection';

const WARN_PERCENT = 75;
const CRITICAL_PERCENT = 90;

/** The server's recent history, drawn with the Monitoring cards; each one opens Monitoring. */
export function OverviewVitals({
    samples,
    range,
    offline,
    cpu,
    memUsed,
    memTotal,
    disk,
    diskUsed,
    diskTotal,
    onOpen,
}: {
    samples: MetricSample[];
    range: MonitoringRange;
    offline: boolean;
    cpu: number | null;
    memUsed: number | null;
    memTotal: number | null;
    disk: number | null;
    diskUsed: number | null;
    diskTotal: number | null;
    onOpen: () => void;
}) {
    const now = useNow();
    const option = RANGES.find((candidate) => candidate.id === range)!;
    const times = samples.map((sample) => Date.parse(sample.recorded_at));
    // Pushed readings carry no peak; they fill the minute that has not been recorded yet.
    const recorded = samples.findLastIndex((sample) => sample.cpu_max !== undefined);
    const timeline = layoutTimeline({
        times,
        recordedUntil: recorded < 0 ? null : times[recorded],
        now,
        span: option.ms,
        period: option.period,
        open: range === '1h',
    });
    const means = (value: (sample: MetricSample) => number | null | undefined) =>
        slotMeans(timeline, samples.map(value));
    // SSH samples never read the counters, so their zero rates are not traffic.
    const rx = (sample: MetricSample) => (sample.net_rx ? sample.net_rx_rate : null);
    const tx = (sample: MetricSample) => (sample.net_tx ? sample.net_tx_rate : null);
    const current = (rate: typeof rx) => (offline ? null : (samples.map(rate).findLast((v) => v != null) ?? null));
    const live = (value: number | null) => (offline ? null : value);

    const charts = {
        cpu: { form: 'columns', values: means((s) => s.cpu_percent), floor: 10, ceiling: 100 },
        memory: { form: 'level', values: means((s) => (s.mem_total > 0 ? s.mem_used : null)), capacity: memTotal },
        network: { form: 'flow', values: means(rx), opposite: means(tx), labels: ['RX', 'TX'] },
        disk: { form: 'level', values: means((s) => (s.disk_total > 0 ? s.disk_used : null)), capacity: diskTotal },
    } satisfies Record<string, MetricChart>;

    const shared = {
        timeline,
        range: option,
        loading: false,
        empty: offline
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
    const diskTone =
        (disk ?? 0) >= CRITICAL_PERCENT
            ? { main: 'text-danger' }
            : (disk ?? 0) >= WARN_PERCENT
              ? { main: 'text-warning' }
              : METRIC_TONES.disk;

    const cards = [
        <MetricCard
            {...shared}
            title="CPU"
            tone={METRIC_TONES.cpu}
            chart={charts.cpu}
            reading={[live(cpu)]}
            format={formatPercent}
            label={percentLabel}
            capacity={100}
            note={() => 'of all cores'}
        />,
        <MetricCard
            {...shared}
            title="Memory"
            tone={METRIC_TONES.memory}
            chart={charts.memory}
            reading={[live(memUsed)]}
            format={formatSize}
            label={sizeLabel}
            capacity={memTotal}
            note={shareOf(memTotal)}
        />,
        <MetricCard
            {...shared}
            title="Network"
            tone={METRIC_TONES.network}
            chart={charts.network}
            reading={[current(rx), current(tx)]}
            format={formatRate}
            label={rateLabel}
        />,
        <MetricCard
            {...shared}
            title="Disk"
            tone={diskTone}
            chart={charts.disk}
            reading={[live(diskUsed)]}
            format={formatSize}
            label={sizeLabel}
            capacity={diskTotal}
            note={shareOf(diskTotal)}
        />,
    ];
    const titles = ['CPU', 'Memory', 'Network', 'Disk'];

    return (
        // The grid keeps an empty second row on wide screens, whose gap the margin takes back.
        <div className="flex shrink-0 flex-col xl:max-h-[27rem] xl:grow">
            <MetricGrid charts={[charts.cpu, charts.memory]}>
                <div className="grid gap-4 sm:grid-cols-2 xl:col-span-2 xl:-mb-4 xl:grid-cols-4 [&_header]:flex-wrap [@media(max-height:850px)]:[&_section>div:last-child]:min-h-26">
                    {cards.map((card, i) => (
                        // The whole card opens Monitoring by pointer; the hidden button serves the keyboard.
                        <div
                            key={titles[i]}
                            onClick={onOpen}
                            className={cn(
                                'relative flex min-w-0 cursor-pointer flex-col rounded-xl *:flex-1 *:transition-colors hover:*:border-foreground/20',
                                'has-[button:focus-visible]:ring-2 has-[button:focus-visible]:ring-ring/50',
                            )}
                        >
                            {card}
                            <button type="button" className="sr-only">
                                {titles[i]} history
                            </button>
                        </div>
                    ))}
                </div>
            </MetricGrid>
        </div>
    );
}
