import { formatBytes } from '../shared/serviceStats';
import type { NodeWorkload } from './swarmTypes';

export function taskCount(count: number): string {
    return `${count} ${count === 1 ? 'task' : 'tasks'}`;
}

const cores = (nanos: number) => String(Number((nanos / 1e9).toFixed(2)));

function Meter({
    label,
    reserved,
    capacity,
    format,
}: {
    label: string;
    reserved: number;
    capacity: number;
    format: (value: number) => string;
}) {
    const free = Math.max(0, capacity - reserved);
    const share = capacity > 0 ? Math.min(100, (reserved / capacity) * 100) : 0;
    const summary = `${format(reserved)} reserved · ${format(free)} free`;
    return (
        <div>
            <div className="flex items-baseline justify-between gap-2 text-[11px] leading-4 text-muted-foreground">
                <span>{label}</span>
                <span className="truncate tabular-nums">{summary}</span>
            </div>
            <div
                role="meter"
                aria-label={`${label} reserved`}
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={Math.round(share)}
                aria-valuetext={summary}
                className="h-1 overflow-hidden rounded-full bg-foreground/10"
            >
                <div
                    className="h-full rounded-full bg-foreground/50"
                    // A small reservation must still show as a sliver.
                    style={{ width: reserved > 0 ? `max(${share}%, 3px)` : 0 }}
                />
            </div>
        </div>
    );
}

export function WorkloadMeters({ workload }: { workload: NodeWorkload }) {
    return (
        <div className="flex flex-col gap-1">
            <Meter label="CPU" reserved={workload.reserved_nano_cpus} capacity={workload.nano_cpus} format={cores} />
            <Meter
                label="RAM"
                reserved={workload.reserved_memory_bytes}
                capacity={workload.memory_bytes}
                format={formatBytes}
            />
        </div>
    );
}
