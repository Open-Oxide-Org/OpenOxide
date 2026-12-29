import { cn } from '../../lib/utils';

export const textTone = (value: number) => (value >= 90 ? 'text-danger' : value >= 75 ? 'text-warning' : undefined);

/** A compact circular gauge with its percentage inside: amber from 75, red from 90. */
export function GaugeRing({
    value,
    ready = true,
    healthy = 'stroke-primary',
}: {
    value: number;
    ready?: boolean;
    /** Stroke below the warning band. */
    healthy?: string;
}) {
    const stroke = value >= 90 ? 'stroke-danger' : value >= 75 ? 'stroke-warning' : healthy;

    return (
        <span aria-hidden className="relative grid size-10 shrink-0 place-items-center">
            <svg viewBox="0 0 40 40" fill="none" strokeWidth="3" className="absolute inset-0 size-full -rotate-90">
                <circle cx="20" cy="20" r="18" className="stroke-muted-foreground/20" />
                {ready && value > 0 && (
                    <circle
                        cx="20"
                        cy="20"
                        r="18"
                        pathLength="100"
                        strokeDasharray={`${Math.min(value, 100)} 100`}
                        className={cn(
                            'transition-[stroke-dasharray] duration-500 motion-reduce:transition-none',
                            stroke,
                        )}
                    />
                )}
            </svg>
            <span
                className={cn(
                    'text-[11px] font-semibold tabular-nums',
                    (ready && textTone(value)) || 'text-foreground',
                )}
            >
                {ready ? `${value}%` : '—'}
            </span>
        </span>
    );
}
