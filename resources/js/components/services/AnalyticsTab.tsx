import { router } from '@inertiajs/react';
import { ChartColumn, Loader2, RefreshCw } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { csrfToken } from '../../lib/csrfToken';
import { cn } from '../../lib/utils';
import { SectionHeader, SlidingGroup, ToolbarButton } from '../ListKit';
import { Button } from '../ui/button';
import { AnalyticsGeography } from './AnalyticsGeography';
import { AnalyticsRanking } from './AnalyticsRanking';
import { AnalyticsStatusCodes } from './AnalyticsStatusCodes';
import { AnalyticsTraffic } from './AnalyticsTraffic';
import { CHART_RANGES, RANGES, type Range, type Ranked, type Report } from './analyticsFormat';
import { EmptyState, LoadingSkeleton } from './ServiceMonitoringTab';
import type { ServiceDetail } from './types';

/** The look of a switch, for a button that already carries the role. */
function Switch({ checked }: { checked: boolean }) {
    return (
        <span
            className={cn(
                'flex h-4 w-7 shrink-0 rounded-full p-0.5 transition-colors',
                checked ? 'bg-primary' : 'bg-muted-foreground/40',
            )}
        >
            <span
                className={cn(
                    'size-3 rounded-full transition-transform',
                    checked ? 'translate-x-3 bg-primary-foreground' : 'bg-background',
                )}
            />
        </span>
    );
}

function TopPaths({ paths, total }: { paths: Ranked[]; total: number }) {
    const rows = paths.map((row) => ({
        ...row,
        title: row.value,
        label: <span className="truncate font-mono">{row.value}</span>,
    }));
    return (
        <section className="@container flex min-w-0 flex-col gap-3 rounded-xl border border-border bg-card p-4">
            <h3 className="text-[13px] font-medium text-foreground">Top paths</h3>
            {rows.length > 0 ? (
                <AnalyticsRanking heading="Path" rows={rows} total={total} />
            ) : (
                <p className="flex flex-1 items-center justify-center py-6 text-xs text-muted-foreground">
                    No paths recorded yet
                </p>
            )}
        </section>
    );
}

function LiveVisitors({ count }: { count: number }) {
    return (
        <div
            title="Unique visitors in the last 5 minutes"
            className="flex h-8 items-center gap-2 rounded-lg border border-border bg-card px-3 text-xs whitespace-nowrap"
        >
            <span aria-hidden className="relative flex size-2">
                {count > 0 && (
                    <span className="absolute inset-0 animate-ping rounded-full bg-success-solid opacity-60 motion-reduce:hidden" />
                )}
                <span
                    className={cn(
                        'relative size-2 rounded-full',
                        count > 0 ? 'bg-success-solid' : 'bg-muted-foreground',
                    )}
                />
            </span>
            <span className="font-semibold text-foreground tabular-nums">{count.toLocaleString()}</span>
            <span className="text-muted-foreground">live</span>
        </div>
    );
}

export function AnalyticsTab({ service }: { service: ServiceDetail }) {
    const [saving, setSaving] = useState(false);

    const setEnabled = (enabled: boolean) => {
        router.patch(
            `/services/${service.id}/analytics`,
            { enabled },
            {
                preserveState: true,
                preserveScroll: true,
                onStart: () => setSaving(true),
                onFinish: () => setSaving(false),
            },
        );
    };

    if (service.analytics_enabled) {
        return <AnalyticsDashboard service={service} saving={saving} onDisable={() => setEnabled(false)} />;
    }

    return (
        <div className="flex w-full flex-col gap-5">
            <SectionHeader title="Analytics" description="HTTP traffic recorded by the proxy." />
            <div className="flex flex-col items-center gap-3 rounded-xl border border-dashed border-border px-4 py-16 text-center">
                <ChartColumn className="size-6 text-muted-foreground" />
                <p className="text-sm font-medium text-foreground">Analytics is off for this service</p>
                <p className="max-w-md text-xs text-muted-foreground">
                    Enabling it records HTTP requests, status codes, latency, bandwidth, paths and regions from the
                    proxy. Only traffic received after you enable it is counted.
                </p>
                <Button size="sm" disabled={saving} onClick={() => setEnabled(true)}>
                    {saving && <Loader2 className="size-3.5 animate-spin" />}
                    Enable Analytics
                </Button>
            </div>
        </div>
    );
}

function AnalyticsDashboard({
    service,
    saving,
    onDisable,
}: {
    service: ServiceDetail;
    saving: boolean;
    onDisable: () => void;
}) {
    const [range, setRange] = useState<Range>('24h');
    const [report, setReport] = useState<Report | null>(null);
    const [error, setError] = useState('');
    const [syncing, setSyncing] = useState(false);
    // A slow response for an earlier range must not overwrite a newer one.
    const latest = useRef(0);

    const load = useCallback(async () => {
        const request = ++latest.current;
        try {
            const res = await fetch(`/services/${service.id}/analytics?range=${range}`, {
                headers: { Accept: 'application/json' },
            });
            if (!res.ok) throw new Error();
            const data = (await res.json()) as Report & { enabled: boolean };
            if (!data.enabled) {
                // Disabled elsewhere since this page loaded.
                router.reload({ only: ['service'] });
            } else if (request === latest.current) {
                setReport(data);
                setError('');
            }
        } catch {
            if (request === latest.current) setError('Analytics could not be loaded.');
        }
    }, [service.id, range]);

    useEffect(() => {
        void load();
        const poll = () => {
            if (!document.hidden) void load();
        };
        const timer = setInterval(poll, 15_000);
        document.addEventListener('visibilitychange', poll);
        return () => {
            clearInterval(timer);
            document.removeEventListener('visibilitychange', poll);
        };
    }, [load]);

    const refresh = async () => {
        setSyncing(true);
        let failure = '';
        try {
            const res = await fetch(`/services/${service.id}/analytics/syncs`, {
                method: 'POST',
                headers: { Accept: 'application/json', 'X-XSRF-TOKEN': csrfToken() },
            });
            if (!res.ok) {
                const body = (await res.json().catch(() => null)) as {
                    message?: string;
                } | null;
                failure = body?.message ?? 'The access log could not be read.';
            }
        } catch {
            failure = 'The access log could not be read.';
        }
        await load();
        if (failure) setError(failure);
        setSyncing(false);
    };

    const current = report?.range === range ? report : null;
    const summary = current?.summary;
    // The live count does not depend on the range, so it stays up while a new range loads.
    const live = report?.live_visitors;

    return (
        <div className="flex w-full min-w-0 flex-col gap-5">
            <div className="flex shrink-0 flex-wrap items-end justify-between gap-x-4 gap-y-2">
                <SectionHeader title="Analytics" description="HTTP traffic recorded by the proxy." />
                <div className="flex flex-wrap items-center gap-2 pb-1 sm:ml-auto">
                    <button
                        type="button"
                        role="switch"
                        aria-checked
                        disabled={saving}
                        onClick={onDisable}
                        className="flex h-8 cursor-pointer items-center gap-2 px-1 text-xs font-medium text-muted-foreground hover:text-foreground disabled:cursor-default disabled:opacity-50"
                    >
                        Enabled
                        <Switch checked />
                    </button>
                    {live !== undefined && <LiveVisitors count={live} />}
                    <SlidingGroup
                        role="group"
                        aria-label="Time range"
                        activeKey={range}
                        className="flex h-8 items-center rounded-lg border border-border bg-card p-0.5"
                    >
                        {RANGES.map((option) => (
                            <button
                                key={option}
                                type="button"
                                aria-pressed={range === option}
                                data-active={range === option}
                                onClick={() => setRange(option)}
                                className={cn(
                                    'relative z-10 h-full cursor-pointer rounded-md px-2.5 text-xs font-medium transition-colors duration-200 outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
                                    range === option
                                        ? 'text-foreground'
                                        : 'text-muted-foreground hover:text-foreground',
                                )}
                            >
                                {option}
                            </button>
                        ))}
                    </SlidingGroup>
                    <ToolbarButton
                        icon={RefreshCw}
                        aria-label="Refresh"
                        title="Refresh"
                        disabled={syncing}
                        onClick={() => void refresh()}
                        className={cn('px-2.5', syncing && '[&_svg]:animate-spin')}
                    />
                </div>
            </div>

            {error && (
                <p role="alert" className="text-xs text-destructive">
                    {error}
                </p>
            )}

            {!current || !summary ? (
                !error && <LoadingSkeleton />
            ) : summary.requests === 0 ? (
                <EmptyState icon={ChartColumn} title={`No traffic in the last ${CHART_RANGES[range].words}`}>
                    Requests appear once this service has a domain and its server's proxy writes the JSON access log. On
                    a server set up earlier, apply the proxy configuration again, then press Refresh.
                </EmptyState>
            ) : (
                <div className="flex min-w-0 flex-col gap-4">
                    <AnalyticsTraffic report={current} />
                    <div className="grid gap-4 xl:grid-cols-2">
                        <AnalyticsStatusCodes report={current} />
                        <TopPaths paths={current.paths} total={summary.requests} />
                    </div>
                    <AnalyticsGeography
                        countries={current.countries}
                        regions={current.regions}
                        total={summary.requests}
                        geoip={current.geoip}
                    />
                </div>
            )}
        </div>
    );
}
