import { Loader2 } from 'lucide-react';
import { type FormEvent, useState } from 'react';
import { cn } from '../../lib/utils';
import { SHEET_INPUT_CLS, SheetField, SwitchRow } from '../shared/SheetFields';
import { Button } from '../ui/button';
import { SheetFooter } from '../ui/sheet';
import { NetworkSheet, SHEET_BODY, SHEET_FORM, type SheetProps } from './NetworkSheet';
import type { PrivateNetwork } from './types';
import { useNetworkRequest } from './useNetworkRequest';

export function AddDeviceSheet({
    onClose,
    onAdded,
    network,
    ...sheet
}: SheetProps & {
    onAdded: (device: { id: number; name: string }) => void;
    network: PrivateNetwork;
}) {
    const [name, setName] = useState('');
    const [ownKey, setOwnKey] = useState(false);
    const [publicKey, setPublicKey] = useState('');
    const [errors, setErrors] = useState<Record<string, string>>({});
    const { send, processing } = useNetworkRequest();

    const submit = (event: FormEvent) => {
        event.preventDefault();
        setErrors({});
        void send<{ id: number }>('POST', `/networks/${network.id}/peers`, {
            body: { kind: 'device', name: name.trim(), public_key: ownKey ? publicKey.trim() : undefined },
            onDone: ({ id }) => {
                onClose();
                onAdded({ id, name: name.trim() });
            },
            onRefused: ({ message, errors: fields }) => setErrors({ ...fields, message }),
        });
    };

    return (
        <NetworkSheet
            {...sheet}
            onClose={onClose}
            title="Add device"
            description="A laptop or phone that reaches your servers through the WireGuard app."
        >
            <form onSubmit={submit} className={SHEET_FORM}>
                <div className={SHEET_BODY}>
                    <SheetField label="Device name" htmlFor="device-name" error={errors.name}>
                        <input
                            id="device-name"
                            value={name}
                            onChange={(event) => setName(event.target.value)}
                            placeholder="Work laptop"
                            maxLength={60}
                            required
                            autoComplete="off"
                            className={SHEET_INPUT_CLS}
                        />
                    </SheetField>
                    <SwitchRow
                        label="Use my own key"
                        hint="The private key stays on the device; the panel only gets the public one."
                        checked={ownKey}
                        onChange={setOwnKey}
                    />
                    {ownKey && (
                        <SheetField label="Public key" htmlFor="device-key" error={errors.public_key}>
                            <input
                                id="device-key"
                                value={publicKey}
                                onChange={(event) => setPublicKey(event.target.value)}
                                placeholder="Paste the WireGuard public key"
                                maxLength={64}
                                required
                                autoComplete="off"
                                spellCheck={false}
                                className={cn(SHEET_INPUT_CLS, 'font-mono text-[13px]')}
                            />
                        </SheetField>
                    )}
                    {errors.message && !errors.name && !errors.public_key && (
                        <p role="alert" className="text-xs/5 text-danger">
                            {errors.message}
                        </p>
                    )}
                </div>
                <SheetFooter>
                    <Button type="submit" disabled={processing || !name.trim() || (ownKey && !publicKey.trim())}>
                        {processing && <Loader2 className="animate-spin" />}
                        Add device
                    </Button>
                </SheetFooter>
            </form>
        </NetworkSheet>
    );
}
