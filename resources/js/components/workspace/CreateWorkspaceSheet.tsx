import { useForm } from '@inertiajs/react';
import { type FormEvent, useId } from 'react';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../ui/sheet';

export function CreateWorkspaceSheet({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
    const id = useId();
    const { data, setData, post, processing, reset, errors, clearErrors } = useForm({ name: '' });
    const name = data.name.trim();

    const submit = (event: FormEvent) => {
        event.preventDefault();
        if (processing || !name) return;
        post('/workspaces', { onSuccess: () => onOpenChange(false) });
    };

    // Cleared once the panel is gone, so the name does not blank out while it slides away.
    const settle = (opened: boolean) => {
        if (opened) return;
        reset();
        clearErrors();
    };

    return (
        <Sheet open={open} onOpenChange={onOpenChange} onOpenChangeComplete={settle}>
            <SheetContent className="p-0 data-[side=right]:max-w-[calc(100%-1.5rem)] sm:data-[side=right]:w-[480px]">
                <SheetHeader className="px-4 py-5 pr-14 sm:px-6 sm:pr-14">
                    <SheetTitle>New workspace</SheetTitle>
                    <SheetDescription className="text-xs">
                        A separate space for servers, projects and people.
                    </SheetDescription>
                </SheetHeader>
                <form onSubmit={submit} className="flex min-h-0 flex-1 flex-col">
                    <div className="min-h-0 flex-1 space-y-1.5 overflow-y-auto px-4 py-5 sm:px-6">
                        <span
                            aria-hidden="true"
                            className={`mx-auto mb-6 flex size-16 items-center justify-center rounded-2xl border text-2xl font-semibold transition-colors sm:size-20 ${name ? 'border-transparent bg-primary/10 text-primary' : 'border-dashed border-border text-muted-foreground/60'}`}
                        >
                            {(Array.from(name)[0] ?? 'W').toUpperCase()}
                        </span>
                        <label htmlFor={id} className="block text-[13px] leading-5 font-medium text-foreground">
                            Name
                        </label>
                        <Input
                            id={id}
                            value={data.name}
                            onChange={(event) => setData('name', event.target.value)}
                            placeholder="Client projects"
                            autoComplete="off"
                            maxLength={80}
                            required
                            autoFocus
                            aria-invalid={!!errors.name}
                            aria-describedby={errors.name ? `${id}-hint ${id}-error` : `${id}-hint`}
                            className="h-9 w-full"
                        />
                        <p id={`${id}-hint`} className="text-xs text-muted-foreground">
                            It starts empty, with you as the owner. Add a photo and members later.
                        </p>
                        {errors.name && (
                            <p id={`${id}-error`} className="text-xs text-destructive">
                                {errors.name}
                            </p>
                        )}
                    </div>
                    <SheetFooter className="px-4 py-3 sm:px-6">
                        <Button type="submit" size="sm" disabled={processing || !name}>
                            {processing ? 'Creating…' : 'Create workspace'}
                        </Button>
                    </SheetFooter>
                </form>
            </SheetContent>
        </Sheet>
    );
}
