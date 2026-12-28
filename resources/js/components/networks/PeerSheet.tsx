import { Check, Copy, Loader2, TriangleAlert } from 'lucide-react';
import { type FormEvent, type ReactNode, useState } from 'react';
import { copyText } from '../../lib/clipboard';
import { formatWhen, fullDate } from '../../lib/deployment-format';
import { cn } from '../../lib/utils';
import { formatBytes } from '../shared/serviceStats';
import { SHEET_INPUT_CLS, SheetField } from '../shared/SheetFields';
import { Button } from '../ui/button';
import { DotLabel } from '../ui/dot-label';
import { SheetFooter } from '../ui/sheet';
import { NetworkSheet, SHEET_BODY, SHEET_FORM, type SheetProps } from './NetworkSheet';
import { PeerStatus } from './PeerStatus';
import { canReach, type NetworkPeer, peerEndpoint, peerState, type PrivateNetwork } from './types';
import { useNetworkRequest } from './useNetworkRequest';

/** A server on the network: how it is reached, and who it links to. */
export function PeerSheet({
    onClose,
    onChanged,
    network,
    peer,
    peers,
    canManage,
    ...sheet
}: SheetProps & {
    onChanged: () => void;
    network: PrivateNetwork;
    peer: NetworkPeer;
    peers: NetworkPeer[];
    canManage: boolean;
}) {
    const [endpoint, setEndpoint] = useState(peer.endpoint_host ?? '');
    const [error, setError] = useState('');
    const { send, processing } = useNetworkRequest();
    const links = peers.filter((other) => other.id !== peer.id && other.enabled && other.status !== 'removing');
    const editable = canManage && peer.status !== 'removing';
    const changed = endpoint.trim() !== (peer.endpoint_host ?? '');
    const unseen =
        peerState(peer) === 'idle' && !peer.last_handshake_at && links.some((link) => link.kind === 'server');

    const submit = (event: FormEvent) => {
        event.preventDefault();
        setError('');
        void send('PATCH', `/networks/${network.id}/peers/${peer.id}`, {
            body: { endpoint_host: endpoint.trim() },
            onDone: () => {
                onChanged();
                onClose();
            },
            onRefused: ({ message }) => setError(message),
        });
    };

    return (
        <NetworkSheet
            {...sheet}
            onClose={onClose}
            title={peer.name}
            description={<span className="font-mono text-xs">{peer.address}</span>}
        >
            <form onSubmit={submit} className={SHEET_FORM}>
                <div className={SHEET_BODY}>
                    {peer.last_error && <Notice tone="danger">{peer.last_error}</Notice>}
                    {unseen && (
                        <Notice tone="warning">
                            No handshake yet. Open {peer.listen_port}/udp in your provider's firewall.
                        </Notice>
                    )}

                    <dl className="-my-2 divide-y divide-border/60 text-xs">
                        <Row label="Status">
                            <PeerStatus peer={peer} />
                        </Row>
                        <Row label="Endpoint">
                            <span className="truncate font-mono">{peerEndpoint(peer) ?? 'None'}</span>
                        </Row>
                        <Row label="Last handshake">
                            <span title={fullDate(peer.last_handshake_at)}>
                                {peer.last_handshake_at ? formatWhen(peer.last_handshake_at) : 'Never'}
                            </span>
                        </Row>
                        <Row label="Received since tunnel start">{formatBytes(peer.rx_bytes)}</Row>
                        <Row label="Sent since tunnel start">{formatBytes(peer.tx_bytes)}</Row>
                        <Row label="Public key">
                            <span className="truncate font-mono" title={peer.public_key}>
                                {peer.public_key}
                            </span>
                            <CopyButton value={peer.public_key} />
                        </Row>
                    </dl>

                    {editable && (
                        <SheetField
                            label="Public endpoint"
                            htmlFor="peer-sheet-endpoint"
                            error={error}
                            hint="Leave empty when others cannot dial this server, such as behind NAT."
                        >
                            <input
                                id="peer-sheet-endpoint"
                                value={endpoint}
                                onChange={(event) => setEndpoint(event.target.value)}
                                placeholder="203.0.113.9"
                                maxLength={253}
                                autoComplete="off"
                                spellCheck={false}
                                className={cn(SHEET_INPUT_CLS, 'font-mono text-[13px]')}
                            />
                        </SheetField>
                    )}

                    <section>
                        <h3 className="text-xs font-medium text-foreground">Links</h3>
                        {links.length === 0 ? (
                            <p className="mt-1.5 text-xs text-muted-foreground">No other members to link to yet.</p>
                        ) : (
                            <ul className="mt-1 divide-y divide-border/60 text-xs">
                                {links.map((link) => (
                                    <li key={link.id} className="flex h-10 items-center gap-3">
                                        <span className="min-w-0 flex-1 truncate text-foreground">{link.name}</span>
                                        <span className="shrink-0 font-mono text-muted-foreground max-sm:hidden">
                                            {link.address}
                                        </span>
                                        <span className="w-24 shrink-0">
                                            {canReach(peer, link) ? (
                                                <PeerStatus peer={link} />
                                            ) : (
                                                <DotLabel
                                                    tone="warning"
                                                    title="Neither side has a public endpoint, so they cannot connect."
                                                >
                                                    No route
                                                </DotLabel>
                                            )}
                                        </span>
                                    </li>
                                ))}
                            </ul>
                        )}
                    </section>
                </div>
                {editable && (
                    <SheetFooter>
                        <Button type="submit" disabled={processing || !changed}>
                            {processing && <Loader2 className="animate-spin" />}
                            Save
                        </Button>
                    </SheetFooter>
                )}
            </form>
        </NetworkSheet>
    );
}

function Row({ label, children }: { label: string; children: ReactNode }) {
    return (
        <div className="flex h-9 min-w-0 items-center justify-between gap-4">
            <dt className="shrink-0 text-muted-foreground">{label}</dt>
            <dd className="flex min-w-0 items-center gap-1.5 text-foreground tabular-nums">{children}</dd>
        </div>
    );
}

function CopyButton({ value }: { value: string }) {
    const [copied, setCopied] = useState(false);
    return (
        <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            aria-label="Copy public key"
            title="Copy public key"
            onClick={() => void copyText(value).then(setCopied)}
        >
            {copied ? <Check className="text-success" /> : <Copy />}
        </Button>
    );
}

function Notice({ tone, children }: { tone: 'danger' | 'warning'; children: ReactNode }) {
    return (
        <p role="note" className="flex items-start gap-2 text-xs/5 text-foreground">
            <TriangleAlert
                aria-hidden
                className={cn('mt-[3px] size-3.5 shrink-0', tone === 'danger' ? 'text-danger' : 'text-warning')}
            />
            <span className="min-w-0 break-words">{children}</span>
        </p>
    );
}
