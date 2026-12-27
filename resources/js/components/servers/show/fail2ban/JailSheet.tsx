import { useHttp } from '@inertiajs/react';
import { Loader2 } from 'lucide-react';
import { type ReactNode, useEffect, useState } from 'react';
import { useRetained } from '../../../../hooks/useRetained';
import { errorMessage } from '../../../../lib/errorMessage';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '../../../ui/sheet';
import type { JailDetail } from './types';

function duration(seconds: number | null) {
    if (seconds === null) return '—';
    if (seconds < 0) return 'Permanent';
    const [size, unit] =
        seconds % 86_400 === 0 && seconds > 0
            ? [86_400, 'day']
            : seconds % 3600 === 0 && seconds > 0
              ? [3600, 'hour']
              : seconds % 60 === 0 && seconds > 0
                ? [60, 'minute']
                : [1, 'second'];
    const count = seconds / size;
    return `${count} ${unit}${count === 1 ? '' : 's'}`;
}

/** A jail's settings, as the running server holds them. Read only. */
export function JailSheet({ serverId, jail, onClose }: { serverId: number; jail: string | null; onClose: () => void }) {
    const http = useHttp<Record<string, never>, JailDetail>({});
    const [detail, setDetail] = useState<JailDetail | null>(null);
    const [problem, setProblem] = useState('');
    const name = useRetained(jail);

    useEffect(() => {
        if (jail === null) return;
        setDetail(null);
        setProblem('');
        void http
            .get(`/servers/${serverId}/fail2ban/jails/${encodeURIComponent(jail)}`, {
                onSuccess: setDetail,
                onHttpException: (response: { data: unknown }) =>
                    setProblem(errorMessage(response.data) ?? 'The jail could not be read.'),
                onNetworkError: () => setProblem('The panel did not answer.'),
            })
            .catch(() => undefined);
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [serverId, jail]);

    const rows: [string, ReactNode][] = detail
        ? [
              ['Ban time', duration(detail.bantime)],
              ['Find time', duration(detail.findtime)],
              ['Max retries', detail.maxretry ?? '—'],
              [detail.source.kind === 'journal' ? 'Journal matches' : 'Log files', detail.source.detail || '—'],
              ['Ignored', detail.ignored.join(', ') || 'Nothing'],
              ['Actions', detail.actions.join(', ') || 'None'],
          ]
        : [];

    return (
        <Sheet open={jail !== null} onOpenChange={(next) => !next && onClose()}>
            <SheetContent
                side="right"
                className="data-[side=right]:max-w-[calc(100vw-1.5rem)] sm:data-[side=right]:max-w-lg"
            >
                <SheetHeader>
                    <SheetTitle className="pr-8 font-mono">{name}</SheetTitle>
                    <SheetDescription>Jail settings. Change them on the server.</SheetDescription>
                </SheetHeader>
                <div className="min-h-0 flex-1 overflow-y-auto p-6">
                    {problem ? (
                        <p role="alert" className="text-xs text-destructive">
                            {problem}
                        </p>
                    ) : !detail ? (
                        <p className="flex items-center gap-2 text-xs text-muted-foreground">
                            <Loader2 aria-hidden className="size-3.5 animate-spin" />
                            Asking the server…
                        </p>
                    ) : (
                        <dl className="divide-y divide-border/70 text-xs">
                            {rows.map(([label, value]) => (
                                <div key={label} className="grid grid-cols-[8rem_1fr] gap-3 py-2.5">
                                    <dt className="text-muted-foreground">{label}</dt>
                                    <dd className="min-w-0 font-mono break-words text-foreground">{value}</dd>
                                </div>
                            ))}
                        </dl>
                    )}
                </div>
            </SheetContent>
        </Sheet>
    );
}
