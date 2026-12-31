import { cn } from '../../lib/utils';
import { queueLook } from './queueJobs';

export function QueueLabel({ queue }: { queue: string }) {
    const { icon: Icon, color } = queueLook(queue);
    return (
        <span className="inline-flex max-w-full min-w-0 items-center gap-1.5 align-middle" title={queue}>
            <Icon aria-hidden className={cn('size-3.5 shrink-0', color)} />
            <span className="truncate">{queue}</span>
        </span>
    );
}
