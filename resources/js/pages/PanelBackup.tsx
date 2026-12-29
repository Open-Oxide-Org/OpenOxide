import { Head, Link, router, useForm } from '@inertiajs/react';
import { Loader2, Play, RefreshCw } from 'lucide-react';
import { type FormEvent, type ReactNode } from 'react';
import { SectionHeader } from '../components/ListKit';
import { PanelSwarmCard } from '../components/settings/PanelSwarmCard';
import { CronScheduleInput } from '../components/shared/CronScheduleInput';
import { destinationOption } from '../components/shared/ResourceIcons';
import { WizardField } from '../components/shared/StepTimeline';
import { Button } from '../components/ui/button';
import { Checkbox } from '../components/ui/checkbox';
import { Input } from '../components/ui/input';
import { SearchSelect } from '../components/ui/search-select';
import { Switch } from '../components/ui/switch';
import { DotLabel } from '../components/ui/dot-label';
import { cronError, describeCron } from '../lib/cron';
import { formatWhen, fullDate } from '../lib/deployment-format';
import { cn } from '../lib/utils';

interface Destination {
    id: number;
    name: string;
    bucket: string;
    provider?: string | null;
    encryption_enabled: boolean;
}

interface Backup {
    destination_id: number;
    prefix: string | null;
    cron_expression: string;
    keep_latest: number;
    enabled: boolean;
    include_app_key: boolean;
    last_status: 'queued' | 'running' | 'succeeded' | 'failed' | 'cancelled' | null;
    last_output: string | null;
    last_output_start?: number;
    last_object_key: string | null;
    last_run_at: string | null;
}

const CARD = 'min-w-0 rounded-xl border border-border bg-card';

const RUN_STATUS = {
    queued: { tone: 'warning', label: 'Queued' },
    running: { tone: 'info', label: 'Running' },
    succeeded: { tone: 'success', label: 'Succeeded' },
    failed: { tone: 'danger', label: 'Failed' },
    cancelled: { tone: 'muted', label: 'Cancelled' },
} as const;

function CardHeader({ title, children }: { title: string; children?: ReactNode }) {
    return (
        <div className="flex h-12 shrink-0 items-center justify-between gap-3 border-b border-border/60 px-5">
            <h3 className="truncate text-sm font-medium text-foreground">{title}</h3>
            {children}
        </div>
    );
}

function Row({ label, title, mono, children }: { label: string; title?: string; mono?: boolean; children: ReactNode }) {
    return (
        <div className="flex items-center justify-between gap-6 py-2.5 text-xs">
            <dt className="shrink-0 text-muted-foreground">{label}</dt>
            <dd title={title} className={cn('min-w-0 truncate text-right text-foreground', mono && 'font-mono')}>
                {children}
            </dd>
        </div>
    );
}

/** The saved settings and the latest run; edits in the form show here only once saved. */
function StatusCard({ backup, destination }: { backup: Backup | null; destination?: Destination }) {
    const status = backup?.last_status && RUN_STATUS[backup.last_status];

    return (
        <section className={CARD}>
            <CardHeader title="Backup status">
                <DotLabel className="shrink-0 text-xs" tone={status ? status.tone : 'muted'}>
                    {status ? status.label : backup ? 'No runs yet' : 'Not set up'}
                </DotLabel>
            </CardHeader>
            <dl className="divide-y divide-border/60 px-5 py-1.5">
                <Row label="Last run" title={fullDate(backup?.last_run_at)}>
                    {backup?.last_run_at ? formatWhen(backup.last_run_at) : 'Never'}
                </Row>
                <Row label="Schedule" title={backup?.cron_expression}>
                    {!backup
                        ? '—'
                        : backup.enabled
                          ? (describeCron(backup.cron_expression) ?? `${backup.cron_expression} (UTC)`)
                          : 'Off, manual runs only'}
                </Row>
                <Row label="Destination" title={destination?.bucket}>
                    {destination?.name ?? '—'}
                </Row>
                <Row label="Retention">
                    {!backup ? '—' : backup.keep_latest === 0 ? 'Every backup' : `Latest ${backup.keep_latest}`}
                </Row>
                <Row label="Latest archive" title={backup?.last_object_key ?? undefined} mono>
                    {backup?.last_object_key ?? '—'}
                </Row>
            </dl>
            {backup?.last_output && (
                <pre className="mx-5 mb-5 max-h-48 overflow-auto rounded-md bg-muted p-3 font-mono text-xs break-words whitespace-pre-wrap">
                    {backup.last_output_start ? '… earlier output is not shown\n' : ''}
                    {backup.last_output}
                </pre>
            )}
        </section>
    );
}

function ContentsCard({ includesKey }: { includesKey: boolean }) {
    return (
        <section className={cn(CARD, 'flex-1')}>
            <CardHeader title="In each archive" />
            <dl className="divide-y divide-border/60 px-5 py-1.5">
                <Row label="SQLite database">Included</Row>
                <Row label="Storage directory">Included</Row>
                <Row label="APP_KEY">{includesKey ? 'Included' : 'Not included, keep your own copy'}</Row>
                <Row label="Logs and update files">Skipped</Row>
            </dl>
        </section>
    );
}

/** How to get an archive back. The panel cannot replace its own database while running, so this is manual. */
function RestoreGuide({ objectKey, destination }: { objectKey: string; destination?: Destination }) {
    const encrypted = objectKey.endsWith('.bin');
    const bucket = destination?.bucket ?? '<bucket>';
    const download = encrypted
        ? `rclone config create s3 s3 provider=Other access_key_id=<key> secret_access_key=<secret> endpoint=<endpoint>
rclone config create vault crypt remote=s3:${bucket} filename_encryption=off password=<encryption key> --obscure
rclone copyto vault:${objectKey.slice(0, -'.bin'.length)} panel.tar.gz`
        : `rclone config create s3 s3 provider=Other access_key_id=<key> secret_access_key=<secret> endpoint=<endpoint>
rclone copyto s3:${bucket}/${objectKey} panel.tar.gz`;

    return (
        <section className={CARD}>
            <CardHeader title="Download and restore" />
            <div className="grid gap-x-8 gap-y-3 p-5 text-xs leading-relaxed text-muted-foreground @3xl:grid-cols-2">
                <div className="flex min-w-0 flex-col gap-3">
                    <p>
                        1. On any machine with rclone, download the latest archive
                        {encrypted && ' and decrypt it with the destination’s encryption key'}:
                    </p>
                    <pre className="overflow-x-auto rounded-md bg-muted p-3 font-mono text-foreground">{download}</pre>
                    <p>
                        2. Stop the panel: <code className="font-mono">systemctl stop openoxide</code> for a binary
                        install, or <code className="font-mono">docker compose stop panel</code> for Docker.
                    </p>
                </div>
                <div className="flex min-w-0 flex-col gap-3">
                    <p>
                        3. Extract the archive into an empty directory. Copy everything except{' '}
                        <code className="font-mono">database/</code> and <code className="font-mono">app.key</code> into
                        the storage directory (<code className="font-mono">/opt/openoxide/storage</code>, or the{' '}
                        <code className="font-mono">openoxide_storage</code> volume).
                    </p>
                    <p>
                        4. In the storage directory, delete <code className="font-mono">database.sqlite-wal</code> and{' '}
                        <code className="font-mono">database.sqlite-shm</code>, then copy the files in{' '}
                        <code className="font-mono">database/</code> there.
                    </p>
                    <p>
                        5. Set <code className="font-mono">APP_KEY</code> in <code className="font-mono">.env</code> to
                        the value in <code className="font-mono">app.key</code> (or the key you saved yourself), then
                        start the panel. Without the original key, stored secrets cannot be decrypted.
                    </p>
                </div>
            </div>
        </section>
    );
}

export default function PanelBackup({
    destinations,
    backup,
    panelOnSwarm,
}: {
    destinations: Destination[];
    backup: Backup | null;
    panelOnSwarm: boolean;
}) {
    const { data, setData, put, processing, errors, isDirty, resetAndClearErrors } = useForm({
        destination_id: backup?.destination_id ?? destinations[0]?.id ?? 0,
        prefix: backup?.prefix ?? '',
        cron_expression: backup?.cron_expression ?? '0 3 * * *',
        keep_latest: backup?.keep_latest ?? 7,
        enabled: backup?.enabled ?? true,
        include_app_key: backup?.include_app_key ?? false,
    });
    const destination = destinations.find((d) => d.id === data.destination_id);
    const savedDestination = destinations.find((d) => d.id === backup?.destination_id);
    const canSave = (isDirty || !backup) && !!destination && cronError(data.cron_expression) === null;
    const running = backup?.last_status === 'queued' || backup?.last_status === 'running';

    const submit = (e: FormEvent) => {
        e.preventDefault();
        if (!canSave || processing) return;
        put('/settings/panel-backup', { preserveScroll: true });
    };

    return (
        <>
            <Head title="Backups" />
            <SectionHeader
                title="Backups"
                description="Back up OpenOxide SQLite database and storage to S3."
                action={
                    destinations.length > 0 && (
                        <>
                            {backup && (
                                <Button
                                    variant="ghost"
                                    size="icon"
                                    className="text-muted-foreground"
                                    aria-label="Refresh"
                                    title="Refresh"
                                    onClick={() => router.reload()}
                                >
                                    <RefreshCw className="size-3.5" />
                                </Button>
                            )}
                            <div className="mr-2 flex items-center gap-2 text-xs text-muted-foreground">
                                <span aria-hidden className="hidden sm:inline">
                                    {data.enabled ? 'Schedule on' : 'Schedule off'}
                                </span>
                                <Switch
                                    aria-label="Run on schedule"
                                    checked={data.enabled}
                                    onCheckedChange={(enabled) => setData('enabled', enabled)}
                                />
                            </div>
                            <Button
                                className="h-9 gap-1.5 px-3 sm:px-4"
                                aria-label={running ? 'Backing up' : 'Backup now'}
                                title={backup ? undefined : 'Save the settings first'}
                                disabled={running || !backup}
                                onClick={() => router.post('/settings/panel-backup/runs', {}, { preserveScroll: true })}
                            >
                                {running ? (
                                    <Loader2 className="size-3.5 animate-spin" />
                                ) : (
                                    <Play className="size-3.5" />
                                )}
                                <span className="hidden sm:inline">{running ? 'Backing up…' : 'Backup now'}</span>
                            </Button>
                        </>
                    )
                }
            />

            <div className="@container flex w-full flex-col gap-4 pb-6">
                <div className="grid gap-4 @3xl:grid-cols-2 @5xl:grid-cols-[minmax(0,3fr)_minmax(0,2fr)]">
                    {destinations.length === 0 ? (
                        <section className={cn(CARD, 'flex items-center justify-center p-8 text-sm')}>
                            <p className="text-center text-muted-foreground">
                                <Link href="/destinations" className="font-semibold text-primary">
                                    Add an S3 destination
                                </Link>{' '}
                                to back up the panel.
                            </p>
                        </section>
                    ) : (
                        <form onSubmit={submit} className={cn(CARD, 'flex flex-col')}>
                            <CardHeader title="Configuration" />
                            <div className="flex flex-1 flex-col gap-5 p-5">
                                <div className="flex flex-col gap-2">
                                    <WizardField label="Destination" required error={errors.destination_id}>
                                        <SearchSelect
                                            aria-label="S3 Destination"
                                            searchPlaceholder="Search destinations…"
                                            value={String(data.destination_id)}
                                            onValueChange={(value) => {
                                                const next = destinations.find((d) => d.id === Number(value));
                                                setData((prev) => ({
                                                    ...prev,
                                                    destination_id: Number(value),
                                                    include_app_key: prev.include_app_key && !!next?.encryption_enabled,
                                                }));
                                            }}
                                            searchable
                                            options={destinations.map((d) => ({
                                                ...destinationOption(d),
                                                label: d.encryption_enabled ? `${d.name} (encrypted)` : d.name,
                                            }))}
                                        />
                                    </WizardField>
                                    {destination && !destination.encryption_enabled && (
                                        <p className="text-xs leading-relaxed text-warning">
                                            Not encrypted: the archive holds private keys in readable form. Turn on
                                            encryption under{' '}
                                            <Link href="/destinations" className="underline underline-offset-2">
                                                Storage
                                            </Link>
                                            .
                                        </p>
                                    )}
                                </div>

                                <WizardField label="Schedule (UTC)" required error={errors.cron_expression}>
                                    <CronScheduleInput
                                        value={data.cron_expression}
                                        onChange={(value) => setData('cron_expression', value)}
                                    />
                                </WizardField>

                                <div className="grid gap-5 sm:grid-cols-2">
                                    <WizardField label="Prefix" htmlFor="pb-prefix" optional error={errors.prefix}>
                                        <Input
                                            id="pb-prefix"
                                            value={data.prefix}
                                            onChange={(e) => setData('prefix', e.target.value)}
                                            placeholder="openoxide"
                                            maxLength={120}
                                            className="font-mono"
                                        />
                                    </WizardField>
                                    <WizardField label="Retention" htmlFor="pb-keep" error={errors.keep_latest}>
                                        <Input
                                            id="pb-keep"
                                            type="number"
                                            min={0}
                                            max={365}
                                            value={data.keep_latest}
                                            onChange={(e) => setData('keep_latest', Number(e.target.value))}
                                            aria-describedby="pb-keep-hint"
                                            className="font-mono"
                                        />
                                        <p id="pb-keep-hint" className="text-[11px] text-muted-foreground">
                                            Backups to keep. 0 keeps all.
                                        </p>
                                    </WizardField>
                                </div>

                                <div className="flex items-start gap-2.5">
                                    <Checkbox
                                        id="pb-key"
                                        className="mt-0.5"
                                        checked={data.include_app_key}
                                        onCheckedChange={(checked) => setData('include_app_key', checked)}
                                        disabled={!destination?.encryption_enabled}
                                    />
                                    <label htmlFor="pb-key" className="flex flex-col gap-1 text-xs">
                                        <span className="font-semibold text-foreground">Include APP_KEY</span>
                                        <span className="text-muted-foreground">
                                            Makes the archive restorable on its own. Needs an encrypting destination.
                                        </span>
                                        {errors.include_app_key && (
                                            <span className="text-destructive">{errors.include_app_key}</span>
                                        )}
                                    </label>
                                </div>
                            </div>

                            <div className="flex h-13 shrink-0 items-center justify-end gap-2 border-t border-border/60 px-5">
                                <p aria-live="polite" className="mr-auto text-xs text-muted-foreground">
                                    {isDirty ? 'Unsaved changes' : backup ? 'All changes saved' : 'Not saved yet'}
                                </p>
                                {isDirty && (
                                    <Button
                                        variant="ghost"
                                        size="sm"
                                        disabled={processing}
                                        onClick={() => resetAndClearErrors()}
                                    >
                                        Discard
                                    </Button>
                                )}
                                <Button type="submit" size="sm" disabled={processing || !canSave}>
                                    {processing ? 'Saving…' : 'Save'}
                                </Button>
                            </div>
                        </form>
                    )}

                    <div className="flex min-w-0 flex-col gap-4">
                        <StatusCard backup={backup} destination={savedDestination} />
                        <ContentsCard includesKey={data.include_app_key} />
                    </div>
                </div>

                <PanelSwarmCard enabled={panelOnSwarm} />

                {backup?.last_object_key && (
                    <RestoreGuide objectKey={backup.last_object_key} destination={savedDestination} />
                )}
            </div>
        </>
    );
}
