import { cn } from '../../lib/utils';
import { countryName, flag, share, trafficLevel, type Ranked } from './analyticsFormat';
import { GRATICULE, LAND, MAP_HEIGHT, MAP_WIDTH, POINTS } from './analyticsWorldMap';

const OUTLINED = new Set(LAND.map(([code]) => code));

export default function AnalyticsTrafficMap({
    countries,
    total,
    active,
    onActive,
}: {
    /** Only rows with a country code, busiest first. */
    countries: Ranked[];
    total: number;
    active: string | null;
    onActive: (code: string | null) => void;
}) {
    const traffic = new Map(countries.map((row) => [row.value, row]));
    const peak = Math.max(1, ...countries.map((row) => row.requests));
    const hovered = active ? traffic.get(active) : undefined;
    const hoveredPoint = active ? POINTS[active] : undefined;

    const country = (row: Ranked) => ({
        tabIndex: 0,
        role: 'img',
        'aria-label': `${countryName(row.value)}: ${row.requests} requests, ${share(row.requests, total)}`,
        className: cn(
            'cursor-pointer stroke-card outline-none transition-opacity duration-200 motion-reduce:transition-none',
            trafficLevel(row.requests, peak).fill,
            hovered && active !== row.value && 'opacity-40',
        ),
        strokeWidth: 0.8,
        vectorEffect: 'non-scaling-stroke' as const,
        onMouseEnter: () => onActive(row.value),
        onMouseLeave: () => onActive(null),
        onFocus: () => onActive(row.value),
        onBlur: () => onActive(null),
    });

    return (
        <div className="relative w-full" onMouseLeave={() => onActive(null)}>
            <svg
                viewBox={`0 0 ${MAP_WIDTH} ${MAP_HEIGHT}`}
                className="block h-auto w-full"
                role="group"
                aria-label="World map of requests by country"
            >
                <path
                    d={GRATICULE}
                    fill="none"
                    className="stroke-foreground/[0.06]"
                    vectorEffect="non-scaling-stroke"
                />
                {LAND.map(([code, d], index) => (
                    <path
                        key={code || index}
                        d={d}
                        className="fill-muted-solid stroke-foreground/15"
                        strokeWidth={0.6}
                        vectorEffect="non-scaling-stroke"
                    />
                ))}
                {LAND.map(([code, d]) => {
                    const row = traffic.get(code);
                    return row && <path key={code} d={d} {...country(row)} />;
                })}
                {/* City states are too small for an outline at this scale. */}
                {countries
                    .filter((row) => !OUTLINED.has(row.value) && POINTS[row.value])
                    .map((row) => (
                        <circle
                            key={row.value}
                            cx={POINTS[row.value][0]}
                            cy={POINTS[row.value][1]}
                            r="6"
                            {...country(row)}
                        />
                    ))}
                {/* Drawn again last, so no neighbour covers its outline. */}
                {hovered && (
                    <path
                        d={LAND.filter(([code]) => code === active)
                            .map(([, d]) => d)
                            .join('')}
                        className="pointer-events-none fill-none stroke-foreground"
                        strokeWidth={1.5}
                        strokeLinejoin="round"
                        vectorEffect="non-scaling-stroke"
                    />
                )}
            </svg>
            {hovered && hoveredPoint && (
                <div
                    className="pointer-events-none absolute z-10 rounded-lg border border-border bg-popover px-3 py-2 text-xs whitespace-nowrap text-popover-foreground shadow-lg"
                    style={{
                        left: `${(hoveredPoint[0] / MAP_WIDTH) * 100}%`,
                        top: `${(hoveredPoint[1] / MAP_HEIGHT) * 100}%`,
                        // Slides from left- to right-aligned across the map, so it never leaves it.
                        transform: `translate(-${(hoveredPoint[0] / MAP_WIDTH) * 100}%, calc(-100% - 14px))`,
                    }}
                >
                    <div className="flex items-center gap-1.5 font-medium">
                        <span
                            aria-hidden
                            className={cn('size-2 rounded-xs', trafficLevel(hovered.requests, peak).bar)}
                        />
                        {flag(hovered.value)} {countryName(hovered.value)}
                    </div>
                    <div className="mt-0.5 text-muted-foreground tabular-nums">
                        <span className="font-medium text-foreground">{hovered.requests.toLocaleString()}</span>{' '}
                        requests · {share(hovered.requests, total)}
                    </div>
                </div>
            )}
        </div>
    );
}
