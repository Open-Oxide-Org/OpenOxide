import { Loader2 } from 'lucide-react';
import { type FormEvent, useEffect, useRef, useState } from 'react';
import { cn } from '../../../../lib/utils';
import { SHEET_INPUT_CLS, SheetField } from '../../../shared/SheetFields';
import { Button } from '../../../ui/button';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../../../ui/sheet';
import { useCreateResource } from './useCreateResource';

export function CreateVolumeSheet({
    open,
    serverId,
    serverName,
    onClose,
    onCreated,
}: {
    open: boolean;
    serverId: number;
    serverName: string;
    onClose: () => void;
    onCreated: () => void;
}) {
    const [name, setName] = useState('');
    const input = useRef<HTMLInputElement>(null);
    const { create, reset, errors, failure, creating } = useCreateResource(
        `/servers/${serverId}/docker/volumes`,
        () => {
            onCreated();
            onClose();
        },
    );

    useEffect(() => {
        if (!open) return;
        setName('');
        reset();
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [open]);

    const submit = (event: FormEvent) => {
        event.preventDefault();
        create({ name: name.trim() });
    };

    return (
        <Sheet open={open} onOpenChange={(next) => !next && onClose()}>
            <SheetContent
                side="right"
                initialFocus={input}
                className="data-[side=right]:max-w-[calc(100vw-1.5rem)] sm:data-[side=right]:max-w-lg"
            >
                <SheetHeader>
                    <SheetTitle className="pr-8">Create volume</SheetTitle>
                    <SheetDescription>A local volume on {serverName}.</SheetDescription>
                </SheetHeader>
                <form onSubmit={submit} className="flex min-h-0 flex-1 flex-col">
                    <div className="flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto p-6">
                        <SheetField
                            label="Name"
                            htmlFor="volume-name"
                            error={errors.name}
                            hint="Letters, digits, dots, dashes and underscores; it starts with a letter or digit."
                        >
                            <input
                                ref={input}
                                id="volume-name"
                                required
                                minLength={2}
                                pattern="[a-zA-Z0-9][a-zA-Z0-9_.\-]+"
                                value={name}
                                onChange={(event) => setName(event.target.value)}
                                placeholder="app-data"
                                autoComplete="off"
                                autoCapitalize="off"
                                spellCheck={false}
                                className={cn(SHEET_INPUT_CLS, 'font-mono text-[13px]')}
                            />
                        </SheetField>
                        {failure && (
                            <p role="alert" className="text-xs text-destructive">
                                {failure}
                            </p>
                        )}
                    </div>
                    <SheetFooter>
                        <Button type="submit" disabled={creating || !name.trim()}>
                            {creating && <Loader2 className="animate-spin" />}
                            Create
                        </Button>
                    </SheetFooter>
                </form>
            </SheetContent>
        </Sheet>
    );
}
