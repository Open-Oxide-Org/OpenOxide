import type { ChartRange } from '../servers/show/MetricCharts';
import type { Timeline } from '../servers/show/chartGeometry';

export const STATUS_CLASSES = [
    { key: 'status_2xx', label: '2xx', name: 'Success', color: 'bg-success-solid', fill: 'fill-success-solid' },
    { key: 'status_3xx', label: '3xx', name: 'Redirect', color: 'bg-info-solid', fill: 'fill-info-solid' },
    { key: 'status_4xx', label: '4xx', name: 'Client error', color: 'bg-warning-solid', fill: 'fill-warning-solid' },
    { key: 'status_5xx', label: '5xx', name: 'Server error', color: 'bg-danger-solid', fill: 'fill-danger-solid' },
] as const;

export type StatusCounts = Record<(typeof STATUS_CLASSES)[number]['key'], number>;

export interface Point extends StatusCounts {
    at: number;
    requests: number;
    bytes_sent: number;
    duration_ms: number;
}

export interface Ranked {
    value: string;
    requests: number;
    bytes_sent: number;
}

export const RANGES = ['1h', '24h', '7d', '30d'] as const;
export type Range = (typeof RANGES)[number];

const HOUR = 3_600_000;

export const CHART_RANGES: Record<Range, ChartRange> = {
    '1h': { id: '1h', words: 'hour', ms: HOUR, tick: HOUR / 6 },
    '24h': { id: '24h', words: '24 hours', ms: 24 * HOUR, tick: 4 * HOUR },
    '7d': { id: '7d', words: '7 days', ms: 168 * HOUR, tick: 24 * HOUR },
    '30d': { id: '30d', words: '30 days', ms: 720 * HOUR, tick: 120 * HOUR },
};

/** One slot per point; the newest is still filling. */
export function trafficTimeline(series: Point[], stepSeconds: number): Timeline {
    const start = (series[0]?.at ?? 0) * 1000;
    const step = stepSeconds * 1000;
    return {
        start,
        end: start + series.length * step,
        step,
        count: series.length,
        slots: series.map((_, slot) => slot),
        open: true,
    };
}

export interface Report {
    range: Range;
    step_seconds: number;
    live_visitors: number;
    summary: StatusCounts & {
        requests: number;
        bytes_sent: number;
        error_rate: number;
        avg_latency_ms: number;
    };
    series: Point[];
    countries: Ranked[];
    regions: Ranked[];
    paths: Ranked[];
}

/** Steps of the traffic map in the Monitoring charts' colors, from few requests to many. */
export const TRAFFIC_LEVELS = [
    { fill: 'fill-metric-disk-alt', bar: 'bg-metric-disk-alt' },
    { fill: 'fill-metric-cpu', bar: 'bg-metric-cpu' },
    { fill: 'fill-metric-memory', bar: 'bg-metric-memory' },
    { fill: 'fill-metric-network', bar: 'bg-metric-network' },
] as const;

/** Square-root steps, so one busy country does not leave all others in the lowest. */
export function trafficLevel(requests: number, peak: number) {
    const step = Math.round(Math.sqrt(requests / Math.max(1, peak)) * TRAFFIC_LEVELS.length);
    return TRAFFIC_LEVELS[Math.min(TRAFFIC_LEVELS.length, Math.max(1, step)) - 1];
}

const regionNames = new Intl.DisplayNames(['en'], { type: 'region' });

/** `Private`, `Unknown` and Cloudflare's `T1` (Tor) are not places on a map. */
export function isCountryCode(code: string): boolean {
    return /^[A-Z]{2}$/.test(code);
}

export function countryName(code: string): string {
    if (code === 'T1') return 'Tor network';
    return isCountryCode(code) ? (regionNames.of(code) ?? code) : code;
}

export function flag(code: string): string {
    if (!isCountryCode(code)) return '🌐';
    return String.fromCodePoint(0x1f1a5 + code.charCodeAt(0), 0x1f1a5 + code.charCodeAt(1));
}

export function share(part: number, total: number): string {
    const percent = total > 0 ? (part / total) * 100 : 0;
    if (percent > 0 && percent < 0.1) return '<0.1%';
    return `${percent.toFixed(1)}%`;
}
