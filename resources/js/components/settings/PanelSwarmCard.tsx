import { useHttp } from '@inertiajs/react';
import { useEffect, useState } from 'react';
import { DotLabel } from '../ui/dot-label';

interface PanelSwarmStatus {
    service: string;
    image: string | null;
    image_digest: string | null;
    replicas_desired: number;
    replicas_running: number;
    update_state: string | null;
    update_message: string | null;
}

interface PanelSwarmResponse {
    enabled: boolean;
    status?: PanelSwarmStatus;
    error?: string;
}

const UPDATE_TONE: Record<string, 'success' | 'warning' | 'danger' | 'info'> = {
    completed: 'success',
    updating: 'info',
    rollback_started: 'warning',
    rollback_completed: 'warning',
    paused: 'danger',
    rollback_paused: 'danger',
};

function Row({ label, children }: { label: string; children: React.ReactNode }) {
    return (
        <div className="flex items-center justify-between gap-3 py-1.5 text-xs">
            <dt className="text-muted-foreground">{label}</dt>
            <dd className="min-w-0 truncate text-right font-mono text-foreground">{children}</dd>
        </div>
    );
}

/** Read-only status of the `openoxide-panel` Swarm stack; shown only when the panel runs as one. */
export function PanelSwarmCard({ enabled }: { enabled: boolean }) {
    const http = useHttp<Record<string, never>, PanelSwarmResponse>({});
    const [response, setResponse] = useState<PanelSwarmResponse | null>(null);

    useEffect(() => {
        if (!enabled) return;
        http.get('/settings/panel-swarm', {
            onSuccess: (data: unknown) => setResponse(data as PanelSwarmResponse),
        }).catch(() => undefined);
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [enabled]);

    if (!enabled) return null;
    const status = response?.status;

    return (
        <section className="rounded-xl border bg-card p-4">
            <div className="flex items-center gap-2">
                <h3 className="text-sm font-medium text-foreground">Panel on Swarm</h3>
                {status && (
                    <DotLabel
                        className="text-xs"
                        tone={status.replicas_running >= status.replicas_desired ? 'success' : 'warning'}
                    >
                        {status.replicas_running}/{status.replicas_desired} running
                    </DotLabel>
                )}
            </div>
            {response?.error ? (
                <p className="mt-2 text-xs text-destructive">{response.error}</p>
            ) : !status ? (
                <p className="mt-2 text-xs text-muted-foreground">Reading the stack…</p>
            ) : (
                <dl className="mt-2 divide-y divide-border">
                    <Row label="Service">{status.service}</Row>
                    <Row label="Database">SQLite (WAL, stop-first updates)</Row>
                    <Row label="Image">{status.image ?? '—'}</Row>
                    <Row label="Digest">{status.image_digest ? status.image_digest.slice(0, 19) : '—'}</Row>
                    <Row label="Update">
                        {status.update_state ? (
                            <DotLabel className="text-xs" tone={UPDATE_TONE[status.update_state] ?? 'muted'}>
                                {status.update_state.replaceAll('_', ' ')}
                            </DotLabel>
                        ) : (
                            'none yet'
                        )}
                    </Row>
                </dl>
            )}
            {status?.update_message && <p className="mt-2 text-xs text-muted-foreground">{status.update_message}</p>}
        </section>
    );
}
