import { Cpu, Server } from 'lucide-react';
import { type FormEvent, useEffect, useRef, useState } from 'react';
import { cn } from '../../../../lib/utils';
import { iconOption } from '../../../shared/OptionIcons';
import { SHEET_INPUT_CLS, SheetField } from '../../../shared/SheetFields';
import { Button } from '../../../ui/button';
import { SearchSelect } from '../../../ui/search-select';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../../../ui/sheet';
import type { ImagePlatform } from './types';

const PLATFORMS = [
    iconOption<ImagePlatform>('default', 'Server default', Server),
    iconOption<ImagePlatform>('linux/amd64', 'linux/amd64', Cpu),
    iconOption<ImagePlatform>('linux/arm64', 'linux/arm64', Cpu),
    iconOption<ImagePlatform>('linux/arm/v7', 'linux/arm/v7', Cpu),
];

/** Hands the reference back; the table shows the pull while it runs. */
export function PullImageSheet({
    open,
    serverName,
    onClose,
    onPull,
}: {
    open: boolean;
    serverName: string;
    onClose: () => void;
    onPull: (reference: string, platform: ImagePlatform) => void;
}) {
    const [reference, setReference] = useState('');
    const [platform, setPlatform] = useState<ImagePlatform>('default');
    const input = useRef<HTMLInputElement>(null);

    useEffect(() => {
        if (!open) return;
        setReference('');
        setPlatform('default');
    }, [open]);

    const value = reference.trim();
    const invalid = value.startsWith('-') || /\s/.test(value);

    const submit = (event: FormEvent) => {
        event.preventDefault();
        if (!value || invalid) return;
        onPull(value, platform);
        onClose();
    };

    return (
        <Sheet open={open} onOpenChange={(next) => !next && onClose()}>
            <SheetContent
                side="right"
                initialFocus={input}
                className="data-[side=right]:max-w-[calc(100vw-1.5rem)] sm:data-[side=right]:max-w-lg"
            >
                <SheetHeader>
                    <SheetTitle className="pr-8">Pull image</SheetTitle>
                    <SheetDescription>Downloads an image onto {serverName}.</SheetDescription>
                </SheetHeader>
                <form onSubmit={submit} className="flex min-h-0 flex-1 flex-col">
                    <div className="flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto p-6">
                        <SheetField
                            label="Image"
                            htmlFor="image-reference"
                            error={invalid ? 'No spaces, and it cannot start with a dash.' : undefined}
                            hint="A private registry works if the server is already signed in to it."
                        >
                            <input
                                ref={input}
                                id="image-reference"
                                required
                                value={reference}
                                onChange={(event) => setReference(event.target.value)}
                                placeholder="nginx:alpine"
                                autoComplete="off"
                                autoCapitalize="off"
                                spellCheck={false}
                                className={cn(SHEET_INPUT_CLS, 'font-mono text-[13px]')}
                            />
                        </SheetField>
                        <SheetField label="Platform">
                            <SearchSelect
                                aria-label="Platform"
                                value={platform}
                                options={PLATFORMS}
                                onValueChange={(next) => setPlatform(next as ImagePlatform)}
                            />
                        </SheetField>
                    </div>
                    <SheetFooter>
                        <Button type="submit" disabled={!value || invalid}>
                            Pull
                        </Button>
                    </SheetFooter>
                </form>
            </SheetContent>
        </Sheet>
    );
}
