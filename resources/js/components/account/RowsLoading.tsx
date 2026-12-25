import { cn } from '../../lib/utils';

export function RowsLoading({ label }: { label: string }) {
    return (
        <div role="status" aria-label={label} className="flex min-h-15 items-center gap-3">
            <span className="size-8 shrink-0 animate-pulse rounded-lg bg-muted motion-reduce:animate-none" />
            <span className="flex flex-1 flex-col gap-2">
                {['w-32', 'w-48'].map((width) => (
                    <span
                        key={width}
                        className={cn('h-2.5 animate-pulse rounded bg-muted motion-reduce:animate-none', width)}
                    />
                ))}
            </span>
        </div>
    );
}
