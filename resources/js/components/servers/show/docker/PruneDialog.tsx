import { Dialog as DialogPrimitive } from '@base-ui/react/dialog';
import { useHttp } from '@inertiajs/react';
import { Loader2 } from 'lucide-react';
import { useCallback, useEffect, useState } from 'react';
import { errorMessage } from '../../../../lib/errorMessage';
import { toast } from '../../../../lib/toast';
import { cn } from '../../../../lib/utils';
import { DIALOG_BACKDROP_MOTION, DIALOG_POPUP_MOTION } from '../../../ListKit';
import { Button } from '../../../ui/button';
import { DotLabel } from '../../../ui/dot-label';
import { shortId } from './resourceParts';
import type { PrunableResource, PrunePreview, PruneResult } from './types';

export interface PruneRequest {
    resource: PrunableResource;
    title: string;
    description: string;
    /** Narrows what the server offers, such as to dangling images. */
    only?: (id: string) => boolean;
    /** When set, this exact text has to be typed first. */
    typeToConfirm?: string;
}

/** Shows what would be removed and what is left alone, then removes exactly what was shown. */
export function PruneDialog({
    serverId,
    request,
    names,
    onClose,
    onPruned,
}: {
    serverId: number;
    request: PruneRequest | null;
    /** By ID, for the items the server only names by ID. */
    names: Map<string, string>;
    onClose: () => void;
    onPruned: () => void;
}) {
    // The last request stays so the content survives the fade-out.
    const [shown, setShown] = useState(request);
    if (request && request !== shown) setShown(request);

    return (
        <DialogPrimitive.Root open={request !== null} onOpenChange={(open) => !open && onClose()}>
            <DialogPrimitive.Portal>
                <DialogPrimitive.Backdrop
                    className={cn('fixed inset-0 z-50 bg-black/60 backdrop-blur-[1px]', DIALOG_BACKDROP_MOTION)}
                />
                <DialogPrimitive.Popup
                    className={cn(
                        'fixed top-1/2 left-1/2 z-50 flex max-h-[calc(100dvh-2rem)] w-[calc(100%-2rem)] max-w-lg -translate-x-1/2 -translate-y-1/2 flex-col rounded-xl border border-border bg-card p-6 shadow-2xl',
                        DIALOG_POPUP_MOTION,
                    )}
                >
                    {shown && (
                        <>
                            <DialogPrimitive.Title className="text-base font-semibold text-foreground">
                                {shown.title}
                            </DialogPrimitive.Title>
                            <DialogPrimitive.Description className="mt-1.5 text-xs leading-relaxed text-muted-foreground">
                                {shown.description}
                            </DialogPrimitive.Description>
                            <Preview
                                serverId={serverId}
                                request={shown}
                                names={names}
                                onClose={onClose}
                                onPruned={onPruned}
                            />
                        </>
                    )}
                </DialogPrimitive.Popup>
            </DialogPrimitive.Portal>
        </DialogPrimitive.Root>
    );
}

/** Mounted with the dialog, so every opening asks the server afresh. */
function Preview({
    serverId,
    request,
    names,
    onClose,
    onPruned,
}: {
    serverId: number;
    request: PruneRequest;
    names: Map<string, string>;
    onClose: () => void;
    onPruned: () => void;
}) {
    const url = `/servers/${serverId}/docker/${request.resource}/prunes`;
    const asking = useHttp<Record<string, never>, PrunePreview>({});
    const removing = useHttp<Record<string, never>, PruneResult>({});
    const [preview, setPreview] = useState<PrunePreview | null>(null);
    const [failure, setFailure] = useState<string | null>(null);
    const [typed, setTyped] = useState('');

    const load = useCallback(() => {
        setFailure(null);
        const fail = () => setFailure('The panel could not work out what would be removed.');
        void asking
            .get(url, {
                onSuccess: setPreview,
                onHttpException: (response: { data: unknown }) =>
                    setFailure(errorMessage(response.data) ?? 'The panel could not work out what would be removed.'),
                onNetworkError: fail,
            })
            .catch(() => {});
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [url]);

    useEffect(load, [load]);

    const wanted = (id: string) => request.only?.(id) ?? true;
    const items = preview?.items.filter((item) => wanted(item.id)) ?? [];
    const skipped = preview?.skipped.filter((skip) => wanted(skip.id)) ?? [];
    const nameOf = (id: string) => names.get(id) ?? shortId(id);
    const blocked =
        items.length === 0 ||
        removing.processing ||
        (request.typeToConfirm !== undefined &&
            typed.trim().toLowerCase() !== request.typeToConfirm.trim().toLowerCase());

    const remove = () => {
        if (blocked) return;
        removing.transform(() => ({ ids: items.map((item) => item.id) }) as never);
        void removing
            .post(url, {
                onSuccess: (result: PruneResult) => {
                    const left = result.skipped.length;
                    toast.success(`Removed ${result.removed.length}${left > 0 ? `, skipped ${left}` : ''}.`);
                    onPruned();
                    onClose();
                },
                onError: (errors: Record<string, unknown>) => {
                    const [first] = Object.values(errors).flat();
                    toast.error(typeof first === 'string' ? first : 'Nothing was removed.');
                },
                onHttpException: (response: { data: unknown }) => {
                    toast.error(errorMessage(response.data) ?? 'Nothing was removed.');
                    onPruned();
                },
                onNetworkError: () => {
                    toast.error('The panel did not answer. Refresh to see what was removed.');
                },
            })
            .catch(() => {});
    };

    return (
        <>
            <div className="mt-4 min-h-24 flex-1 overflow-y-auto rounded-lg border border-border/70 text-xs">
                {failure ? (
                    <div className="flex flex-col items-center gap-2 px-4 py-6 text-center text-muted-foreground">
                        <span>{failure}</span>
                        <Button type="button" size="sm" variant="outline" onClick={load}>
                            Try again
                        </Button>
                    </div>
                ) : preview === null ? (
                    <div className="flex items-center justify-center gap-2 py-8 text-muted-foreground">
                        <Loader2 className="size-4 animate-spin" /> Asking the server…
                    </div>
                ) : items.length === 0 && skipped.length === 0 ? (
                    <p className="py-8 text-center text-muted-foreground">Nothing to remove.</p>
                ) : (
                    <ul className="divide-y divide-border/60">
                        {items.map((item) => (
                            <li key={item.id} className="flex items-center gap-3 px-3 py-2">
                                <DotLabel tone="danger" className="flex-1 font-mono">
                                    {item.name || nameOf(item.id)}
                                </DotLabel>
                                <span className="shrink-0 text-muted-foreground">Will be removed</span>
                            </li>
                        ))}
                        {skipped.map((skip) => (
                            <li key={skip.id} className="flex items-center gap-3 px-3 py-2">
                                <DotLabel tone="muted" className="flex-1 font-mono">
                                    {nameOf(skip.id)}
                                </DotLabel>
                                <span className="max-w-1/2 truncate text-muted-foreground" title={skip.reason}>
                                    Kept: {skip.reason}
                                </span>
                            </li>
                        ))}
                    </ul>
                )}
            </div>
            {request.typeToConfirm !== undefined && items.length > 0 && (
                <label className="mt-3 block space-y-1.5 text-xs text-muted-foreground">
                    <span>
                        Type <span className="font-mono text-foreground">{request.typeToConfirm}</span> to confirm
                    </span>
                    <input
                        value={typed}
                        onChange={(event) => setTyped(event.target.value)}
                        onKeyDown={(event) => event.key === 'Enter' && remove()}
                        autoComplete="off"
                        autoCapitalize="off"
                        spellCheck={false}
                        className="h-8 w-full rounded-md border border-input bg-background px-2.5 font-mono text-xs text-foreground outline-none focus:border-foreground/40"
                    />
                </label>
            )}
            <div className="mt-5 flex justify-end gap-2">
                <DialogPrimitive.Close className="h-8 rounded-md border border-border px-3 text-xs font-medium text-foreground transition-colors hover:bg-secondary">
                    Cancel
                </DialogPrimitive.Close>
                <button
                    type="button"
                    disabled={blocked}
                    onClick={remove}
                    className="flex h-8 items-center gap-1.5 rounded-md bg-destructive px-3 text-xs font-medium text-destructive-foreground transition-opacity hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-50"
                >
                    {removing.processing && <Loader2 className="size-3.5 animate-spin" />}
                    {items.length > 0 ? `Remove ${items.length}` : 'Remove'}
                </button>
            </div>
        </>
    );
}
