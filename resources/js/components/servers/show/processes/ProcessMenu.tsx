import { CircleStop, Copy, Hash, MoreHorizontal, Skull } from 'lucide-react';
import { copyText } from '../../../../lib/clipboard';
import { toast } from '../../../../lib/toast';
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuSeparator,
    DropdownMenuTrigger,
} from '../../../ui/dropdown';
import { RowAction } from '../../../ui/table';
import { canSignal, formatElapsed, type ProcessEntry, type Signal } from './processes';
import { STATES } from './states';

/** A row's actions, under the details narrow screens leave out of the table. */
export function ProcessMenu({
    process,
    busy,
    onSignal,
}: {
    process: ProcessEntry;
    busy: boolean;
    onSignal: (signal: Signal) => void;
}) {
    const copy = (what: string, text: string) =>
        void copyText(text).then((ok) => ok && toast.success(`${what} copied.`));
    const disabled = busy || !canSignal(process);
    const facts = [
        `PID ${process.pid}`,
        process.user,
        STATES[process.state].label,
        `${process.threads} ${process.threads === 1 ? 'thread' : 'threads'}`,
        `up ${formatElapsed(process.uptime_seconds)}`,
    ];

    return (
        <DropdownMenu>
            <DropdownMenuTrigger render={<RowAction label={`Actions for ${process.name} (${process.pid})`} />}>
                <MoreHorizontal className="size-4" />
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="w-72">
                <div className="space-y-1 px-2.5 pt-1.5 pb-1">
                    <p className="truncate text-[13px] font-medium text-foreground">{process.name}</p>
                    <p className="text-[11px]/4 text-muted-foreground tabular-nums">{facts.join(' · ')}</p>
                    <p className="line-clamp-3 font-mono text-[11px]/4 break-all text-muted-foreground">
                        {process.command}
                    </p>
                </div>
                <DropdownMenuSeparator />
                <DropdownMenuItem onClick={() => copy('PID', String(process.pid))} className="text-xs">
                    <Hash className="size-3.5" /> Copy PID
                </DropdownMenuItem>
                <DropdownMenuItem onClick={() => copy('Command', process.command)} className="text-xs">
                    <Copy className="size-3.5" /> Copy command
                </DropdownMenuItem>
                <DropdownMenuSeparator />
                <DropdownMenuItem disabled={disabled} onClick={() => onSignal('term')} className="text-xs">
                    <CircleStop className="size-3.5" /> Terminate
                    <SignalName>SIGTERM</SignalName>
                </DropdownMenuItem>
                <DropdownMenuItem
                    disabled={disabled}
                    variant="destructive"
                    onClick={() => onSignal('kill')}
                    className="text-xs"
                >
                    <Skull className="size-3.5" /> Force kill
                    <SignalName>SIGKILL</SignalName>
                </DropdownMenuItem>
            </DropdownMenuContent>
        </DropdownMenu>
    );
}

function SignalName({ children }: { children: string }) {
    return <span className="ml-auto font-mono text-[10.5px] opacity-60">{children}</span>;
}
