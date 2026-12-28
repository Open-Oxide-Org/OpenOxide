import { useForm } from '@inertiajs/react';
import { Loader2 } from 'lucide-react';
import type { FormEvent } from 'react';
import { cn } from '../../lib/utils';
import { SHEET_INPUT_CLS, SheetField } from '../shared/SheetFields';
import { Button } from '../ui/button';
import { SheetFooter } from '../ui/sheet';
import { refusedFields } from './formErrors';
import { NetworkSheet, SHEET_BODY, SHEET_FORM, type SheetProps } from './NetworkSheet';
import { DEFAULT_CIDR, DEFAULT_PORT } from './types';

export function CreateNetworkSheet({ onClose, ...sheet }: SheetProps) {
    const form = useForm({ name: '', cidr: DEFAULT_CIDR, listen_port: String(DEFAULT_PORT) });

    const submit = (event: FormEvent) => {
        event.preventDefault();
        form.transform((data) => ({ ...data, listen_port: Number(data.listen_port) || DEFAULT_PORT }));
        form.post('/networks', {
            preserveScroll: true,
            onSuccess: () => {
                form.reset();
                onClose();
            },
            onHttpException: (response) => {
                const fields = refusedFields(response.data, ['name', 'cidr', 'listen_port']);
                if (!fields) return;
                form.setError(fields);
                return false;
            },
        });
    };

    return (
        <NetworkSheet
            {...sheet}
            onClose={onClose}
            title="Create network"
            description="An encrypted WireGuard mesh between your servers and devices."
        >
            <form onSubmit={submit} className={SHEET_FORM}>
                <div className={SHEET_BODY}>
                    <SheetField label="Name" htmlFor="network-name" error={form.errors.name}>
                        <input
                            id="network-name"
                            value={form.data.name}
                            onChange={(event) => form.setData('name', event.target.value)}
                            placeholder="Private network"
                            maxLength={60}
                            required
                            autoComplete="off"
                            className={SHEET_INPUT_CLS}
                        />
                    </SheetField>
                    <SheetField
                        label="Address range"
                        htmlFor="network-cidr"
                        error={form.errors.cidr}
                        hint="A private range your servers do not use yet. It cannot be changed later."
                    >
                        <input
                            id="network-cidr"
                            value={form.data.cidr}
                            onChange={(event) => form.setData('cidr', event.target.value)}
                            placeholder={DEFAULT_CIDR}
                            required
                            autoComplete="off"
                            spellCheck={false}
                            className={cn(SHEET_INPUT_CLS, 'font-mono text-[13px]')}
                        />
                    </SheetField>
                    <SheetField
                        label="UDP port"
                        htmlFor="network-port"
                        error={form.errors.listen_port}
                        hint="Opened on each server's firewall when it joins. Open it at your cloud provider too."
                    >
                        <input
                            id="network-port"
                            type="number"
                            min={1}
                            max={65535}
                            value={form.data.listen_port}
                            onChange={(event) => form.setData('listen_port', event.target.value)}
                            required
                            className={cn(SHEET_INPUT_CLS, 'font-mono text-[13px]')}
                        />
                    </SheetField>
                </div>
                <SheetFooter>
                    <Button type="submit" disabled={form.processing || !form.data.name.trim()}>
                        {form.processing && <Loader2 className="animate-spin" />}
                        Create network
                    </Button>
                </SheetFooter>
            </form>
        </NetworkSheet>
    );
}
