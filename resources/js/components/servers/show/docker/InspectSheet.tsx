import { useHttp } from '@inertiajs/react';
import { Check, Copy, Loader2, RefreshCw, ServerOff, X } from 'lucide-react';
import { type ReactNode, useCallback, useEffect, useRef, useState } from 'react';
import { copyText } from '../../../../lib/clipboard';
import { JsonCode } from '../../../shared/JsonCode';
import { Button } from '../../../ui/button';
import { Sheet, SheetClose, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '../../../ui/sheet';
import { TableEmpty } from '../../../ui/table';

export interface InspectTarget {
    url: string;
    title: string;
    subtitle: string;
}

export function InspectSheet({ target, onClose }: { target: InspectTarget | null; onClose: () => void }) {
    // The last target stays so the content survives the slide-out.
    const [shown, setShown] = useState(target);
    if (target && target !== shown) setShown(target);

    return (
        <DockerSheet open={target !== null} onClose={onClose}>
            {shown && <InspectPanel key={shown.url} target={shown} />}
        </DockerSheet>
    );
}

function InspectPanel({ target }: { target: InspectTarget }) {
    const inspection = useInspectJson(target.url);

    return (
        <>
            <DockerSheetHeader title={target.title} subtitle={target.subtitle}>
                <CopyJson json={inspection.json} />
            </DockerSheetHeader>
            <InspectView inspection={inspection} />
        </>
    );
}

/** The frame both Docker side sheets share: edge to edge, no footer. */
export function DockerSheet({ open, onClose, children }: { open: boolean; onClose: () => void; children: ReactNode }) {
    const panel = useRef<HTMLDivElement>(null);

    return (
        <Sheet open={open} onOpenChange={(next) => !next && onClose()}>
            <SheetContent
                ref={panel}
                // Otherwise the first header control takes focus and shows its ring.
                initialFocus={panel}
                side="right"
                showCloseButton={false}
                className="overflow-hidden bg-card outline-none data-[side=right]:h-[calc(100dvh-1.5rem)] data-[side=right]:w-[calc(100%-1.5rem)] sm:data-[side=right]:max-w-4xl"
            >
                {children}
            </SheetContent>
        </Sheet>
    );
}

export function DockerSheetHeader({
    title,
    subtitle,
    children,
}: {
    title: string;
    subtitle: string;
    /** Controls before the close button. */
    children?: ReactNode;
}) {
    return (
        <SheetHeader className="flex-row items-center gap-2 border-border/60 py-2.5 pr-3 pl-5">
            <div className="min-w-0 flex-1">
                <SheetTitle className="truncate text-sm leading-5" title={title}>
                    {title}
                </SheetTitle>
                <SheetDescription className="truncate font-mono text-[11px] leading-4" title={subtitle}>
                    {subtitle}
                </SheetDescription>
            </div>
            {children}
            <SheetClose render={<Button variant="ghost" size="icon-sm" aria-label="Close" title="Close (Esc)" />}>
                <X />
            </SheetClose>
        </SheetHeader>
    );
}

export function CopyJson({ json }: { json: string | null }) {
    const [copied, setCopied] = useState(false);

    useEffect(() => {
        if (!copied) return;
        const timer = window.setTimeout(() => setCopied(false), 1500);
        return () => window.clearTimeout(timer);
    }, [copied]);

    return (
        <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label="Copy JSON"
            title="Copy JSON"
            disabled={json === null}
            onClick={() => json !== null && void copyText(json).then((ok) => ok && setCopied(true))}
        >
            {copied ? <Check /> : <Copy />}
        </Button>
    );
}

/** The server masks secrets before this arrives. */
export function useInspectJson(url: string) {
    const http = useHttp<Record<string, never>, unknown>({});
    const [json, setJson] = useState<string | null>(null);
    const [failed, setFailed] = useState(false);

    const load = useCallback(() => {
        setFailed(false);
        const fail = () => setFailed(true);
        void http
            .get(url, {
                onSuccess: (response) => setJson(JSON.stringify(response, null, 2)),
                onHttpException: fail,
                onNetworkError: fail,
            })
            .catch(fail);
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [url]);

    useEffect(load, [load]);

    return { json, failed, load };
}

export function InspectView({ inspection }: { inspection: ReturnType<typeof useInspectJson> }) {
    const { json, failed, load } = inspection;

    if (failed) {
        return (
            <Unreadable
                title="Inspect could not be read"
                reason="The panel could not reach this server."
                onRetry={load}
            />
        );
    }
    if (json === null) return <Reading />;

    return <JsonCode value={json} className="min-h-0 flex-1 overflow-x-hidden [&_td]:[overflow-wrap:anywhere]" />;
}

export function Reading() {
    return (
        <TableEmpty
            className="appear-late flex-1 rounded-none! border-0! bg-transparent!"
            icon={<Loader2 className="size-8 animate-spin" strokeWidth={1.5} />}
            title="Asking the server…"
        />
    );
}

export function Unreadable({ title, reason, onRetry }: { title: string; reason: string; onRetry: () => void }) {
    return (
        <TableEmpty
            className="flex-1 rounded-none! border-0! bg-transparent!"
            icon={<ServerOff className="size-8" strokeWidth={1.5} />}
            title={title}
            hint={reason}
            action={
                <Button type="button" size="sm" variant="outline" onClick={onRetry}>
                    <RefreshCw /> Try again
                </Button>
            }
        />
    );
}
