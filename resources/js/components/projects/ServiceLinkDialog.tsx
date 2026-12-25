import { Dialog as DialogPrimitive } from '@base-ui/react/dialog';
import { useForm } from '@inertiajs/react';
import type { FormEvent } from 'react';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import type { ServiceCardItem } from './ServiceCard';

const URL_KEYS: Record<string, string> = {
    redis: 'REDIS_URL',
    mongodb: 'MONGODB_URL',
    libsql: 'LIBSQL_URL',
};

function suggestedKey(target: ServiceCardItem): string {
    if (target.kind === 'database') return URL_KEYS[target.db_kind ?? ''] ?? 'DATABASE_URL';
    const name = target.name
        .toUpperCase()
        .replace(/[^A-Z0-9]+/g, '_')
        .replace(/^[0-9_]+|_+$/g, '');
    return name ? `${name}_URL` : 'SERVICE_URL';
}

/** Confirms the wire just drawn from `source` to the `target` it should use. */
export function ServiceLinkDialog({
    source,
    target,
    onClose,
}: {
    source: ServiceCardItem;
    target: ServiceCardItem;
    onClose: () => void;
}) {
    // A database only ever uses another by following it as a replica.
    const replica = source.kind === 'database';
    const form = useForm({ target_service_id: target.id, env_key: replica ? '' : suggestedKey(target) });
    const error = form.errors.env_key || form.errors.target_service_id;

    const submit = (event: FormEvent) => {
        event.preventDefault();
        form.post(`/services/${source.id}/links`, { preserveScroll: true, onSuccess: onClose });
    };

    return (
        <DialogPrimitive.Root open onOpenChange={(open) => !open && onClose()}>
            <DialogPrimitive.Portal>
                <DialogPrimitive.Backdrop className="fixed inset-0 z-50 bg-black/60 backdrop-blur-[1px]" />
                <DialogPrimitive.Popup className="fixed top-1/2 left-1/2 z-50 w-[calc(100%-2rem)] max-w-sm -translate-x-1/2 -translate-y-1/2 rounded-xl border border-border bg-card p-6 shadow-2xl">
                    <DialogPrimitive.Title className="text-base font-semibold break-words text-foreground">
                        {replica ? 'Make a replica' : 'Link services'}
                    </DialogPrimitive.Title>
                    <DialogPrimitive.Description className="mt-1.5 text-xs leading-relaxed break-words text-muted-foreground">
                        {replica
                            ? `${source.name} will follow ${target.name} as its primary and stop keeping writes of its own. Redeploy it to apply.`
                            : `Adds a variable to ${source.name} with the internal URL of ${target.name}. Redeploy to apply.`}
                    </DialogPrimitive.Description>
                    <form onSubmit={submit}>
                        {!replica && (
                            <label className="mt-3 block space-y-1.5 text-xs text-muted-foreground">
                                <span>Variable name</span>
                                <Input
                                    value={form.data.env_key}
                                    onChange={(event) => form.setData('env_key', event.target.value)}
                                    autoComplete="off"
                                    autoCapitalize="off"
                                    spellCheck={false}
                                    required
                                    className="font-mono"
                                />
                            </label>
                        )}
                        {error && (
                            <p role="alert" className="mt-2 text-xs break-words text-destructive">
                                {error}
                            </p>
                        )}
                        <div className="mt-5 flex justify-end gap-2">
                            <Button type="button" variant="outline" className="h-8 px-3 text-xs" onClick={onClose}>
                                Cancel
                            </Button>
                            <Button type="submit" className="h-8 px-3 text-xs" disabled={form.processing}>
                                {form.processing ? 'Linking…' : 'Link'}
                            </Button>
                        </div>
                    </form>
                </DialogPrimitive.Popup>
            </DialogPrimitive.Portal>
        </DialogPrimitive.Root>
    );
}
