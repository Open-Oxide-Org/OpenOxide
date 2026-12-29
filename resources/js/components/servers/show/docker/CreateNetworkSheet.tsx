import { Layers, Loader2, Network } from 'lucide-react';
import { type FormEvent, useEffect, useRef, useState } from 'react';
import { cn } from '../../../../lib/utils';
import { SHEET_INPUT_CLS, SheetField, SwitchRow } from '../../../shared/SheetFields';
import { Button } from '../../../ui/button';
import { SearchSelect, type SearchSelectOption } from '../../../ui/search-select';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../../../ui/sheet';
import type { NetworkDriver } from './types';
import { useCreateResource } from './useCreateResource';

const DRIVERS: (SearchSelectOption & { value: NetworkDriver })[] = [
    {
        value: 'bridge',
        label: 'Bridge',
        detail: 'Containers on this server only',
        icon: <Network className="text-muted-foreground" />,
    },
    {
        value: 'overlay',
        label: 'Overlay',
        detail: 'Across a swarm; needs a swarm manager',
        icon: <Layers className="text-muted-foreground" />,
    },
];

const EMPTY = {
    name: '',
    driver: 'bridge' as NetworkDriver,
    subnet: '',
    gateway: '',
    internal: false,
    attachable: false,
};

export function CreateNetworkSheet({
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
    const [form, setForm] = useState(EMPTY);
    const input = useRef<HTMLInputElement>(null);
    const { create, reset, errors, failure, creating } = useCreateResource(
        `/servers/${serverId}/docker/networks`,
        () => {
            onCreated();
            onClose();
        },
    );
    const set = (changes: Partial<typeof EMPTY>) => setForm((current) => ({ ...current, ...changes }));

    useEffect(() => {
        if (!open) return;
        setForm(EMPTY);
        reset();
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [open]);

    const submit = (event: FormEvent) => {
        event.preventDefault();
        create({
            name: form.name.trim(),
            driver: form.driver,
            subnet: form.subnet.trim() || undefined,
            gateway: form.gateway.trim() || undefined,
            internal: form.internal,
            attachable: form.attachable,
        });
    };

    const text = (field: 'name' | 'subnet' | 'gateway', placeholder: string) => ({
        id: `network-${field}`,
        value: form[field],
        onChange: (event: { target: { value: string } }) => set({ [field]: event.target.value }),
        placeholder,
        autoComplete: 'off',
        autoCapitalize: 'off',
        spellCheck: false,
        className: cn(SHEET_INPUT_CLS, 'font-mono text-[13px]'),
    });

    return (
        <Sheet open={open} onOpenChange={(next) => !next && onClose()}>
            <SheetContent
                side="right"
                initialFocus={input}
                className="data-[side=right]:max-w-[calc(100vw-1.5rem)] sm:data-[side=right]:max-w-lg"
            >
                <SheetHeader>
                    <SheetTitle className="pr-8">Create network</SheetTitle>
                    <SheetDescription>A Docker network on {serverName}.</SheetDescription>
                </SheetHeader>
                <form onSubmit={submit} className="flex min-h-0 flex-1 flex-col">
                    <div className="flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto p-6">
                        <SheetField label="Name" htmlFor="network-name" error={errors.name}>
                            <input ref={input} required {...text('name', 'app-network')} />
                        </SheetField>
                        <SheetField label="Driver" error={errors.driver}>
                            <SearchSelect
                                aria-label="Driver"
                                value={form.driver}
                                options={DRIVERS}
                                onValueChange={(next) => set({ driver: next as NetworkDriver })}
                            />
                        </SheetField>
                        <SheetField label="Subnet" htmlFor="network-subnet" optional error={errors.subnet}>
                            <input {...text('subnet', '172.30.0.0/16')} />
                        </SheetField>
                        <SheetField
                            label="Gateway"
                            htmlFor="network-gateway"
                            optional
                            error={errors.gateway}
                            hint="Needs a subnet."
                        >
                            <input required={false} disabled={!form.subnet.trim()} {...text('gateway', '172.30.0.1')} />
                        </SheetField>
                        <SwitchRow
                            label="Internal"
                            hint="No route to the outside."
                            checked={form.internal}
                            onChange={(internal) => set({ internal })}
                        />
                        <SwitchRow
                            label="Attachable"
                            hint="Lets standalone containers join an overlay network."
                            checked={form.attachable}
                            onChange={(attachable) => set({ attachable })}
                        />
                        {failure && (
                            <p role="alert" className="text-xs text-destructive">
                                {failure}
                            </p>
                        )}
                    </div>
                    <SheetFooter>
                        <Button type="submit" disabled={creating || !form.name.trim()}>
                            {creating && <Loader2 className="animate-spin" />}
                            Create
                        </Button>
                    </SheetFooter>
                </form>
            </SheetContent>
        </Sheet>
    );
}
