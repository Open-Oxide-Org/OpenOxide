import { router, useForm } from '@inertiajs/react';
import { Loader2, Trash2 } from 'lucide-react';
import { type FormEvent, useState } from 'react';
import { cn } from '../../lib/utils';
import { ConfirmDialog } from '../ListKit';
import { SHEET_INPUT_CLS, SheetField } from '../shared/SheetFields';
import { Button } from '../ui/button';
import { SheetFooter } from '../ui/sheet';
import { refusedFields } from './formErrors';
import { NetworkSheet, SHEET_BODY, SHEET_FORM, type SheetProps } from './NetworkSheet';
import { INTERFACE, type PrivateNetwork } from './types';

export function NetworkSettingsSheet({
    onClose,
    network,
    hasServers,
    ...sheet
}: SheetProps & {
    network: PrivateNetwork;
    hasServers: boolean;
}) {
    const form = useForm({ name: network.name, listen_port: String(network.listen_port) });
    const [confirming, setConfirming] = useState(false);

    const submit = (event: FormEvent) => {
        event.preventDefault();
        form.transform((data) => ({ name: data.name, listen_port: Number(data.listen_port) || network.listen_port }));
        form.patch(`/networks/${network.id}`, {
            preserveScroll: true,
            onSuccess: onClose,
            onHttpException: (response) => {
                const fields = refusedFields(response.data, ['name', 'listen_port']);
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
            title="Network settings"
            description={
                <span className="font-mono text-xs">
                    {network.cidr} · {INTERFACE} · MTU {network.mtu}
                </span>
            }
        >
            <form onSubmit={submit} className={SHEET_FORM}>
                <div className={SHEET_BODY}>
                    <SheetField label="Name" htmlFor="network-settings-name" error={form.errors.name}>
                        <input
                            id="network-settings-name"
                            value={form.data.name}
                            onChange={(event) => form.setData('name', event.target.value)}
                            maxLength={60}
                            required
                            autoComplete="off"
                            className={SHEET_INPUT_CLS}
                        />
                    </SheetField>
                    <SheetField
                        label="UDP port"
                        htmlFor="network-settings-port"
                        error={form.errors.listen_port}
                        hint={hasServers ? 'Remove the servers to change the port.' : undefined}
                    >
                        <input
                            id="network-settings-port"
                            type="number"
                            min={1}
                            max={65535}
                            value={form.data.listen_port}
                            onChange={(event) => form.setData('listen_port', event.target.value)}
                            disabled={hasServers}
                            required
                            className={cn(SHEET_INPUT_CLS, 'font-mono text-[13px]')}
                        />
                    </SheetField>
                    <div className="flex items-center justify-between gap-4 border-t border-border pt-5">
                        <div className="min-w-0">
                            <p className="text-xs font-medium text-foreground">Delete network</p>
                            <p className="mt-0.5 text-[11px] leading-snug text-muted-foreground">
                                {hasServers
                                    ? 'Remove every server from the network first.'
                                    : 'Devices lose their configuration.'}
                            </p>
                        </div>
                        <Button
                            type="button"
                            variant="destructive"
                            size="icon"
                            className="size-8"
                            aria-label="Delete network"
                            title="Delete network"
                            disabled={hasServers}
                            onClick={() => setConfirming(true)}
                        >
                            <Trash2 />
                        </Button>
                    </div>
                </div>
                <SheetFooter>
                    <Button type="submit" disabled={form.processing || !form.data.name.trim()}>
                        {form.processing && <Loader2 className="animate-spin" />}
                        Save
                    </Button>
                </SheetFooter>
            </form>
            <ConfirmDialog
                open={confirming}
                onClose={() => setConfirming(false)}
                onConfirm={() => router.delete(`/networks/${network.id}`, { onSuccess: onClose })}
                title="Delete network"
                description={`"${network.name}" and its devices are removed from the panel.`}
            />
        </NetworkSheet>
    );
}
