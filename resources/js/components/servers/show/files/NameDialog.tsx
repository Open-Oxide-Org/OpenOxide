import { Dialog as DialogPrimitive } from '@base-ui/react/dialog';
import { type FormEvent, useState } from 'react';
import { cn } from '../../../../lib/utils';
import { DIALOG_BACKDROP_MOTION, DIALOG_POPUP_MOTION } from '../../../ListKit';
import { Button } from '../../../ui/button';
import { Input } from '../../../ui/input';

/** Asks for one file or folder name. */
export function NameDialog({
    open,
    title,
    description,
    initial = '',
    confirmLabel,
    onClose,
    onSubmit,
}: {
    open: boolean;
    title: string;
    description: string;
    initial?: string;
    confirmLabel: string;
    onClose: () => void;
    /** Resolves to true once done, which closes the dialog. */
    onSubmit: (name: string) => Promise<boolean>;
}) {
    return (
        <DialogPrimitive.Root open={open} onOpenChange={(next) => !next && onClose()}>
            <DialogPrimitive.Portal>
                <DialogPrimitive.Backdrop
                    className={cn('fixed inset-0 z-50 bg-black/60 backdrop-blur-[1px]', DIALOG_BACKDROP_MOTION)}
                />
                <DialogPrimitive.Popup
                    className={cn(
                        'fixed top-1/2 left-1/2 z-50 w-[calc(100%-2rem)] max-w-sm -translate-x-1/2 -translate-y-1/2 rounded-xl border border-border bg-card p-6 shadow-2xl',
                        DIALOG_POPUP_MOTION,
                    )}
                >
                    <DialogPrimitive.Title className="text-base font-semibold text-foreground">
                        {title}
                    </DialogPrimitive.Title>
                    <DialogPrimitive.Description className="mt-1.5 text-xs leading-relaxed break-all text-muted-foreground">
                        {description}
                    </DialogPrimitive.Description>
                    <NameForm initial={initial} confirmLabel={confirmLabel} onClose={onClose} onSubmit={onSubmit} />
                </DialogPrimitive.Popup>
            </DialogPrimitive.Portal>
        </DialogPrimitive.Root>
    );
}

/** Unmounts with the popup, so every opening starts from `initial`. */
function NameForm({
    initial,
    confirmLabel,
    onClose,
    onSubmit,
}: {
    initial: string;
    confirmLabel: string;
    onClose: () => void;
    onSubmit: (name: string) => Promise<boolean>;
}) {
    const [name, setName] = useState(initial);
    const [busy, setBusy] = useState(false);
    const invalid = name === '' || name === '.' || name === '..' || name.includes('/');

    const submit = async (event: FormEvent) => {
        event.preventDefault();
        if (invalid || busy || name === initial) return;
        setBusy(true);
        if (await onSubmit(name)) onClose();
        else setBusy(false);
    };

    return (
        <form onSubmit={submit}>
            <Input
                autoFocus
                aria-label="Name"
                value={name}
                onChange={(event) => setName(event.target.value)}
                maxLength={255}
                autoComplete="off"
                autoCapitalize="off"
                spellCheck={false}
                className="mt-4 font-mono text-xs"
            />
            <div className="mt-5 flex justify-end gap-2">
                <Button type="button" variant="outline" size="sm" onClick={onClose}>
                    Cancel
                </Button>
                <Button type="submit" size="sm" disabled={invalid || busy || name === initial}>
                    {confirmLabel}
                </Button>
            </div>
        </form>
    );
}
