import { Loader2 } from 'lucide-react';
import { type FormEvent, useEffect, useRef, useState } from 'react';
import { cn } from '../../../lib/utils';
import { SHEET_INPUT_CLS, SheetField } from '../../shared/SheetFields';
import { Button } from '../../ui/button';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../../ui/sheet';
import type { usePackageRuns } from './PackageRunSheet';

export function InstallPackageSheet({
    open,
    onClose,
    serverName,
    manager,
    runs,
}: {
    open: boolean;
    onClose: () => void;
    serverName: string;
    manager: string;
    runs: ReturnType<typeof usePackageRuns>;
}) {
    const [name, setName] = useState('');
    const [error, setError] = useState<string>();
    const input = useRef<HTMLInputElement>(null);

    useEffect(() => {
        if (!open) return;
        setName('');
        setError(undefined);
    }, [open]);

    const submit = (event: FormEvent) => {
        event.preventDefault();
        setError(undefined);
        runs.start('install', [name.trim()], { onStarted: onClose, onInvalid: setError });
    };

    return (
        <Sheet open={open} onOpenChange={(next) => !next && onClose()}>
            {/* The floating panel is inset from the right, so a full-width one would hang off a phone. */}
            <SheetContent
                side="right"
                initialFocus={input}
                className="data-[side=right]:max-w-[calc(100vw-1.5rem)] sm:data-[side=right]:max-w-lg"
            >
                <SheetHeader>
                    <SheetTitle className="pr-8">Install package</SheetTitle>
                    <SheetDescription>
                        Installs on {serverName} with {manager}.
                    </SheetDescription>
                </SheetHeader>
                <form onSubmit={submit} className="flex min-h-0 flex-1 flex-col">
                    <div className="flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto p-6">
                        <SheetField
                            label="Package name"
                            htmlFor="package-name"
                            error={error}
                            hint="The exact name. Nothing is removed to make room for it."
                        >
                            <input
                                ref={input}
                                id="package-name"
                                required
                                value={name}
                                onChange={(event) => setName(event.target.value)}
                                placeholder="htop"
                                autoComplete="off"
                                autoCapitalize="off"
                                spellCheck={false}
                                className={cn(SHEET_INPUT_CLS, 'font-mono text-[13px]')}
                            />
                        </SheetField>
                    </div>
                    <SheetFooter>
                        <Button type="button" variant="outline" onClick={onClose}>
                            Cancel
                        </Button>
                        <Button type="submit" disabled={runs.starting || !name.trim()}>
                            {runs.starting && <Loader2 className="animate-spin" />}
                            Install
                        </Button>
                    </SheetFooter>
                </form>
            </SheetContent>
        </Sheet>
    );
}
