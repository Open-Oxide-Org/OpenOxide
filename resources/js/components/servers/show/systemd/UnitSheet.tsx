import { Check, Copy, RefreshCw } from 'lucide-react';
import { type ReactNode, useCallback, useEffect, useState } from 'react';
import { toast } from 'sonner';
import { copyText } from '../../../../lib/clipboard';
import { cn } from '../../../../lib/utils';
import { YamlCodeEditor } from '../../../lazy';
import { LogViewer } from '../../../services/LogViewer';
import { Button } from '../../../ui/button';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '../../../ui/sheet';
import { UnitJournal } from './UnitJournal';
import type { UnitDocument } from './UnitMenu';
import { getJson, unitUrl } from './useSystemd';

export interface OpenUnit {
    name: string;
    document: UnitDocument;
}

/** A unit's file or journal, read-only. */
export function UnitSheet({
    serverId,
    target,
    onClose,
}: {
    serverId: number;
    target: OpenUnit | null;
    onClose: () => void;
}) {
    // The last target stays while the sheet slides out.
    const [shown, setShown] = useState(target);
    if (target && target !== shown) setShown(target);

    return (
        <Sheet open={target !== null} onOpenChange={(open) => !open && onClose()}>
            <SheetContent
                side="right"
                className="overflow-hidden p-0 data-[side=right]:max-w-[calc(100vw-1.5rem)] sm:data-[side=right]:max-w-[min(920px,calc(100vw-1.5rem))]"
            >
                <SheetHeader>
                    <SheetTitle>{shown?.name}</SheetTitle>
                    <SheetDescription>
                        {shown?.document === 'file' ? 'Unit file, read-only.' : 'Latest journal entries.'}
                    </SheetDescription>
                </SheetHeader>
                {shown &&
                    (shown.document === 'file' ? (
                        <Document key={`${shown.name}:${shown.document}`} serverId={serverId} {...shown} />
                    ) : (
                        <UnitJournal key={shown.name} serverId={serverId} name={shown.name} />
                    ))}
            </SheetContent>
        </Sheet>
    );
}

function Document({ serverId, name, document }: OpenUnit & { serverId: number }) {
    const [text, setText] = useState<string | null>(null);
    const [failure, setFailure] = useState<string | null>(null);
    const [loading, setLoading] = useState(true);

    const load = useCallback(() => {
        const path = document === 'file' ? '' : '/logs';
        setLoading(true);
        getJson<{ text: string }>(`${unitUrl(serverId, name)}${path}`)
            .then((result) => {
                setText(result.text);
                setFailure(null);
            })
            .catch((error: Error) => setFailure(error.message))
            .finally(() => setLoading(false));
    }, [serverId, name, document]);

    useEffect(load, [load]);

    const refresh = (
        <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label="Refresh"
            title="Refresh"
            disabled={loading}
            onClick={load}
        >
            <RefreshCw className={cn('size-3.5', loading && 'animate-spin')} />
        </Button>
    );

    if (document === 'file' && text !== null && !failure) {
        return <UnitFile text={text} refresh={refresh} />;
    }

    return (
        <LogViewer
            logs={text}
            emptyText={failure ?? (loading ? 'Reading…' : 'Nothing to show.')}
            className="min-h-0 flex-1"
            actions={refresh}
        />
    );
}

function UnitFile({ text, refresh }: { text: string; refresh: ReactNode }) {
    const [copied, setCopied] = useState(false);

    const copy = async () => {
        if (!(await copyText(text))) return void toast.error('Could not copy the unit file.');
        setCopied(true);
        setTimeout(() => setCopied(false), 1500);
    };

    return (
        <div className="flex min-h-0 flex-1 flex-col">
            <div className="flex shrink-0 justify-end gap-1 border-y border-border px-5 py-1.5 text-muted-foreground">
                <Button
                    type="button"
                    variant="ghost"
                    size="icon-sm"
                    aria-label="Copy unit file"
                    title="Copy unit file"
                    onClick={() => void copy()}
                >
                    {copied ? <Check className="size-3.5 text-success" /> : <Copy className="size-3.5" />}
                </Button>
                {refresh}
            </div>
            <YamlCodeEditor
                value={text.trimEnd()}
                language="properties"
                readOnly
                readOnlyHint="Read-only. Unit files cannot be edited here."
                wrap
                findShortcut
                className="min-h-0 flex-1 [&_.cm-content]:py-2"
            />
        </div>
    );
}
