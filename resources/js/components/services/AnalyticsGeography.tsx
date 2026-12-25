import { lazy, Suspense, useState } from 'react';
import { cn } from '../../lib/utils';
import { SlidingGroup } from '../ListKit';
import {
    countryName,
    flag,
    isCountryCode,
    share,
    TRAFFIC_LEVELS,
    trafficLevel,
    unplacedReason,
    type Ranked,
    type Report,
} from './analyticsFormat';
import { AnalyticsRanking } from './AnalyticsRanking';

// The outlines are ~130 kB, so only this panel pays for them.
const TrafficMap = lazy(() => import('./AnalyticsTrafficMap'));

export function AnalyticsGeography({
    countries,
    regions,
    total,
    geoip,
}: {
    countries: Ranked[];
    regions: Ranked[];
    total: number;
    geoip: Report['geoip'];
}) {
    const [view, setView] = useState<'countries' | 'regions'>('countries');
    const [active, setActive] = useState<string | null>(null);
    const located = countries.filter((row) => isCountryCode(row.value));
    const unlocated = countries.filter((row) => !isCountryCode(row.value));
    const unlocatedRequests = unlocated.reduce((sum, row) => sum + row.requests, 0);
    const requestsOf = new Map(located.map((row) => [row.value, row.requests]));
    const peak = Math.max(...requestsOf.values());
    const showRegions = view === 'regions' && regions.length > 0;
    // The map colors every country; the list stays as short as the other rankings.
    const rows = (showRegions ? regions : located.slice(0, 10)).map((row) => {
        const code = row.value.split('-')[0];
        const name = showRegions ? `${row.value} · ${countryName(code)}` : countryName(code);
        return {
            ...row,
            title: name,
            // A region wears its country's color on the map.
            tone: trafficLevel(requestsOf.get(code) ?? row.requests, peak).bar,
            label: (
                <>
                    <span aria-hidden>{flag(code)}</span>
                    <span className="truncate">{name}</span>
                </>
            ),
        };
    });

    return (
        <section className="@container flex min-w-0 flex-col gap-3 rounded-xl border border-border bg-card p-4">
            <header className="flex min-h-8 items-center justify-between gap-3">
                <h3 className="text-[13px] font-medium text-foreground">Geography</h3>
                {regions.length > 0 && (
                    <SlidingGroup
                        role="group"
                        aria-label="Rank by"
                        activeKey={view}
                        className="flex rounded-lg border border-border p-0.5"
                    >
                        {(['countries', 'regions'] as const).map((option) => (
                            <button
                                key={option}
                                type="button"
                                aria-pressed={view === option}
                                data-active={view === option}
                                onClick={() => setView(option)}
                                className={cn(
                                    'relative z-10 cursor-pointer rounded-md px-2.5 py-1 text-xs font-medium capitalize transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
                                    view === option ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
                                )}
                            >
                                {option}
                            </button>
                        ))}
                    </SlidingGroup>
                )}
            </header>
            <div className="grid items-center gap-x-8 gap-y-4 @3xl:grid-cols-[minmax(0,1.5fr)_minmax(0,1fr)]">
                <div className="relative min-w-0">
                    <Suspense
                        fallback={
                            <div className="aspect-[1000/442] w-full animate-pulse rounded-lg bg-muted motion-reduce:animate-none" />
                        }
                    >
                        <TrafficMap countries={located} total={total} active={active} onActive={setActive} />
                    </Suspense>
                    {located.length > 0 && (
                        <div className="mt-3 flex items-center gap-2 text-[11px] text-muted-foreground">
                            <span>Fewer</span>
                            <span aria-hidden className="flex gap-0.5">
                                {TRAFFIC_LEVELS.map(({ bar }) => (
                                    <span
                                        key={bar}
                                        className={cn('h-2 w-6 first:rounded-l-xs last:rounded-r-xs', bar)}
                                    />
                                ))}
                            </span>
                            <span>More requests</span>
                        </div>
                    )}
                    {located.length === 0 && (
                        <p className="mt-3 text-center text-xs text-balance text-muted-foreground">
                            {unplacedReason(unlocated, geoip)}
                        </p>
                    )}
                    {geoip === 'db_ip' && (
                        <a
                            href="https://db-ip.com"
                            target="_blank"
                            rel="noreferrer"
                            className="mt-2 block text-[11px] text-muted-foreground hover:text-foreground"
                        >
                            IP geolocation by DB-IP
                        </a>
                    )}
                </div>
                <div className="@container flex min-w-0 flex-col gap-3 self-start">
                    {rows.length > 0 && (
                        <AnalyticsRanking
                            heading={showRegions ? 'Region' : 'Country'}
                            rows={rows}
                            total={total}
                            active={showRegions ? null : active}
                            onActive={(value) => setActive(value?.split('-')[0] ?? null)}
                        />
                    )}
                    {unlocatedRequests > 0 && !showRegions && (
                        <p
                            className="flex justify-between gap-3 text-xs text-muted-foreground tabular-nums"
                            title={unlocated.map((row) => `${countryName(row.value)}: ${row.requests}`).join(', ')}
                        >
                            <span>Local or unknown</span>
                            <span>
                                {unlocatedRequests.toLocaleString()} · {share(unlocatedRequests, total)}
                            </span>
                        </p>
                    )}
                </div>
            </div>
        </section>
    );
}
