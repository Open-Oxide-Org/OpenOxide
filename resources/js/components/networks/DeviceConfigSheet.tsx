import { Check, Copy, Download, Loader2, TriangleAlert } from 'lucide-react';
import { QRCodeSVG } from 'qrcode.react';
import { useEffect, useRef, useState } from 'react';
import { copyText } from '../../lib/clipboard';
import { type ApiResult, swarmRequest } from '../services/swarm/api';
import { Button } from '../ui/button';
import { SheetFooter } from '../ui/sheet';
import { NetworkSheet, SHEET_BODY, type SheetProps } from './NetworkSheet';
import type { NetworkPeer, PrivateNetwork } from './types';

interface DeviceConfig {
    filename: string;
    config: string;
    /** `false` when the device keeps its own key and has to fill it in. */
    complete: boolean;
}

/** Each server adds about 150 characters; past this phones struggle to read the code. */
const MAX_QR_SERVERS = 8;

function download({ filename, config }: DeviceConfig) {
    const url = URL.createObjectURL(new Blob([config], { type: 'text/plain' }));
    const link = document.createElement('a');
    link.href = url;
    link.download = filename;
    link.click();
    URL.revokeObjectURL(url);
}

/** The page unmounts it once closed, so the private key it shows does not outlive the sheet. */
export function DeviceConfigSheet({
    onClose,
    onViewed,
    network,
    device,
    ...sheet
}: SheetProps & {
    onViewed: () => void;
    network: PrivateNetwork;
    device: Pick<NetworkPeer, 'id' | 'name'>;
}) {
    const [result, setResult] = useState<ApiResult<DeviceConfig> | null>(null);
    const [copied, setCopied] = useState(false);
    const asked = useRef(false);

    useEffect(() => {
        // Every view is audited, so strict mode must not send two.
        if (asked.current) return;
        asked.current = true;
        void swarmRequest<DeviceConfig>('GET', `/networks/${network.id}/peers/${device.id}/config`).then((answer) => {
            setResult(answer);
            if (answer.ok) onViewed();
        });
    }, [network.id, device.id, onViewed]);

    const config = result?.ok ? result.data : null;
    const servers = config ? config.config.split('[Peer]').length - 1 : 0;
    const scannable = config !== null && config.complete && servers > 0 && servers <= MAX_QR_SERVERS;
    const note =
        config === null
            ? null
            : servers === 0
              ? 'No server on this network can be dialed yet. Add one, then open this again.'
              : !config.complete
                ? 'This device keeps its own key. Put it in the PrivateKey line of the file before importing.'
                : !scannable
                  ? 'This network has too many servers for a QR code. Import the file instead.'
                  : null;

    return (
        <NetworkSheet
            {...sheet}
            onClose={onClose}
            title={device.name}
            description="Scan or import this in the WireGuard app. Only traffic to the private network goes through it."
        >
            <div className={SHEET_BODY}>
                {result === null && (
                    <p className="flex flex-1 items-center justify-center gap-2 text-xs text-muted-foreground">
                        <Loader2 className="size-4 animate-spin" /> Preparing the configuration…
                    </p>
                )}
                {result?.ok === false && (
                    <p role="alert" className="text-xs/5 text-danger">
                        {result.message}
                    </p>
                )}
                {scannable && (
                    // Always black on white, with the quiet zone inside the SVG, so cameras read it in either theme.
                    <div className="mx-auto aspect-square w-full max-w-[320px] shrink-0 overflow-hidden rounded-xl border bg-white">
                        <QRCodeSVG
                            value={config.config}
                            level="L"
                            marginSize={4}
                            bgColor="#ffffff"
                            fgColor="#000000"
                            title="WireGuard configuration QR code"
                            className="size-full"
                        />
                    </div>
                )}
                {note && (
                    <p role="note" className="flex items-start gap-2 text-xs/5 text-muted-foreground">
                        <TriangleAlert aria-hidden className="mt-[3px] size-3.5 shrink-0 text-warning" />
                        {note}
                    </p>
                )}
                {config?.complete && servers > 0 && (
                    <p className="text-center text-xs/5 text-muted-foreground">
                        This holds the device's private key. Use it on one device only.
                    </p>
                )}
            </div>
            {config && servers > 0 && (
                <SheetFooter>
                    <Button
                        type="button"
                        variant="outline"
                        size="icon"
                        aria-label="Copy configuration"
                        title="Copy configuration"
                        onClick={() => void copyText(config.config).then(setCopied)}
                    >
                        {copied ? <Check className="text-success" /> : <Copy />}
                    </Button>
                    <Button type="button" className="h-9" onClick={() => download(config)}>
                        <Download />
                        Download .conf
                    </Button>
                </SheetFooter>
            )}
        </NetworkSheet>
    );
}
