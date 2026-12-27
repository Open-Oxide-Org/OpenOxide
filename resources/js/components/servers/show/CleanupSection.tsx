import { Dialog as DialogPrimitive } from '@base-ui/react/dialog';
import { BrushCleaning, History, Loader2, RefreshCw, ServerOff, Target, Trash2, TriangleAlert } from 'lucide-react';
import { type ReactNode, useCallback, useEffect, useState } from 'react';
import { useRetained } from '../../../hooks/useRetained';
import { useStaleFollowUp } from '../../../hooks/useStaleFollowUp';
import { csrfToken } from '../../../lib/csrfToken';
import { cronError } from '../../../lib/cron';
import { formatDuration, formatWhen, fullDate } from '../../../lib/deployment-format';
import { errorMessage } from '../../../lib/errorMessage';
import { toast } from '../../../lib/toast';
import { cn } from '../../../lib/utils';
import { DIALOG_BACKDROP_MOTION, DIALOG_POPUP_MOTION } from '../../ListKit';
import { CronScheduleInput } from '../../shared/CronScheduleInput';
import { formatBytes } from '../../shared/serviceStats';
import { Button } from '../../ui/button';
import { Checkbox } from '../../ui/checkbox';
import { Switch } from '../../ui/switch';
import { DataTable, TableEmpty, Td, Th, Tr } from '../../ui/table';
import { StateDot } from '../ServerSections';

/** The card surface of the Overview section. */
const CARD = 'rounded-xl border border-border bg-card';
const USAGE_GRID = 'grid grid-cols-1 gap-4 @lg:grid-cols-2 @5xl:grid-cols-4';

type CleanupTarget = 'images' | 'containers' | 'volumes' | 'build_cache' | 'networks';
type DiskCategory = Exclude<CleanupTarget, 'networks'>;
type RunStatus = 'running' | 'succeeded' | 'failed';
type RunTrigger = 'manual' | 'schedule';

interface DiskUsageCategory {
    total_count: number;
    active_count: number;
    size_bytes: number;
    reclaimable_bytes: number;
    reclaimable_percent: number;
}

interface CleanupSettings {
    enabled: boolean;
    schedule: string;
    targets: CleanupTarget[];
    last_run_at: string | null;
    last_status: RunStatus | null;
    last_reclaimed_bytes: number | null;
}

interface CleanupRun {
    id: number;
    trigger: RunTrigger;
    targets: CleanupTarget[];
    status: RunStatus;
    reclaimed_bytes: number;
    error: string | null;
    started_at: string;
    finished_at: string | null;
}

interface CleanupReport {
    available: boolean;
    error: string | null;
    disk_usage: Record<DiskCategory, DiskUsageCategory> | null;
    settings: CleanupSettings;
    runs: CleanupRun[];
    stale: boolean;
}

interface CleanupRunResult {
    run: CleanupRun;
    disk_usage: CleanupReport['disk_usage'];
    reclaimed_bytes: number;
}

type SettingsDraft = Pick<CleanupSettings, 'enabled' | 'schedule' | 'targets'>;

const TARGETS: Record<CleanupTarget, { label: string; short: string; warning: string }> = {
    images: {
        label: 'Unused images',
        short: 'Images',
        warning: 'Images that no container uses are removed and have to be pulled or built again.',
    },
    containers: {
        label: 'Stopped containers',
        short: 'Containers',
        warning: 'Stopped containers are removed along with their logs and writable layers.',
    },
    build_cache: {
        label: 'Build cache',
        short: 'Build cache',
        warning: 'Cached build layers are removed, so the next builds take longer.',
    },
    networks: {
        label: 'Unused networks',
        short: 'Networks',
        warning: 'Networks that no container is attached to are removed.',
    },
    volumes: {
        label: 'Unused volumes',
        short: 'Volumes',
        warning:
            'Anonymous volumes that no container uses are deleted with all their data. Named volumes are kept. This cannot be undone.',
    },
};

const SCHEDULE_TARGETS: CleanupTarget[] = ['images', 'containers', 'build_cache', 'networks', 'volumes'];
const CLEAN_ALL_TARGETS: CleanupTarget[] = ['containers', 'images', 'build_cache', 'networks'];

const CATEGORIES: { id: DiskCategory; title: string }[] = [
    { id: 'images', title: 'Images' },
    { id: 'containers', title: 'Containers' },
    { id: 'volumes', title: 'Volumes' },
    { id: 'build_cache', title: 'Build cache' },
];

const RUN_STATUS = {
    running: { state: 'restarting', label: 'Running' },
    succeeded: { state: 'running', label: 'Succeeded' },
    failed: { state: 'failed', label: 'Failed' },
} as const;

const TRIGGER_LABEL: Record<RunTrigger, string> = { manual: 'Manual', schedule: 'Scheduled' };

async function request<T>(url: string, method: 'GET' | 'POST' | 'PUT' = 'GET', body?: object): Promise<T> {
    const response = await fetch(url, {
        method,
        headers: {
            Accept: 'application/json',
            'Content-Type': 'application/json',
            'X-XSRF-TOKEN': csrfToken(),
        },
        ...(body && { body: JSON.stringify(body) }),
    });
    const payload: unknown = await response.json().catch(() => null);
    if (!response.ok || payload === null) {
        throw new Error(errorMessage(payload) ?? `The panel answered with status ${response.status}.`);
    }
    return payload as T;
}

const messageOf = (error: unknown) => (error instanceof Error ? error.message : 'The request failed.');

const sameTargets = (a: CleanupTarget[], b: CleanupTarget[]) =>
    a.length === b.length && a.every((target) => b.includes(target));

export function CleanupSection({
    serverId,
    active,
    canAdminister,
}: {
    serverId: number;
    active: boolean;
    canAdminister: boolean;
}) {
    const url = `/servers/${serverId}/cleanup`;
    const [report, setReport] = useState<CleanupReport | null>(null);
    const [failure, setFailure] = useState<string | null>(null);
    const [loading, setLoading] = useState(false);
    const [cleaning, setCleaning] = useState<CleanupTarget[] | null>(null);
    const [confirming, setConfirming] = useState<CleanupTarget | null>(null);
    const asked = useRetained(confirming) ?? 'images';
    const [confirmingAll, setConfirmingAll] = useState(false);
    const [root, setRoot] = useState<HTMLDivElement | null>(null);
    const sheet = root?.closest<HTMLElement>('[data-slot="sheet-content"]') ?? undefined;

    const reload = useCallback(
        async (refresh = false) => {
            setLoading(true);
            try {
                setReport(await request<CleanupReport>(refresh ? `${url}?refresh=1` : url));
                setFailure(null);
            } catch (error) {
                setFailure(messageOf(error));
            } finally {
                setLoading(false);
            }
        },
        [url],
    );

    useEffect(() => {
        if (active && report === null && !loading) void reload();
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [active, url]);

    useStaleFollowUp(report, loading || cleaning !== null, () => void reload());

    const clean = async (targets: CleanupTarget[]) => {
        setConfirming(null);
        setConfirmingAll(false);
        setCleaning(targets);
        try {
            const result = await request<CleanupRunResult>(`${url}/run`, 'POST', { targets });
            setReport(
                (current) =>
                    current && {
                        ...current,
                        disk_usage: result.disk_usage ?? current.disk_usage,
                        runs: [result.run, ...current.runs.filter((run) => run.id !== result.run.id)],
                    },
            );
            if (result.run.status === 'failed') toast.error(result.run.error ?? 'Cleanup failed');
            else if (result.run.status === 'running') toast.info('Cleanup is running');
            else toast.success(`Reclaimed ${formatBytes(result.reclaimed_bytes)}`);
            await reload();
        } catch (error) {
            toast.error(messageOf(error));
        } finally {
            setCleaning(null);
        }
    };

    if (report === null) {
        if (failure !== null) {
            return (
                <div className="@container flex flex-col gap-4">
                    <UsageToolbar status="Unavailable" loading={loading} onReload={() => void reload(true)} />
                    <TableEmpty
                        className="border-border! bg-card!"
                        icon={<ServerOff className="size-8" strokeWidth={1.5} />}
                        title="Disk usage could not be read"
                        hint={failure}
                    />
                </div>
            );
        }
        return <CleanupSkeleton />;
    }

    const usage = report.available ? report.disk_usage : null;
    const reclaimable = usage && CATEGORIES.reduce((sum, { id }) => sum + usage[id].reclaimable_bytes, 0);
    const total = usage && CATEGORIES.reduce((sum, { id }) => sum + usage[id].size_bytes, 0);
    const busy = cleaning !== null;
    // Without usage the empty state already explains `report.error`.
    const warning = failure ?? (usage && report.error);

    return (
        <div ref={setRoot} className="@container flex h-full min-h-0 flex-1 flex-col gap-8 overflow-y-auto pb-1">
            <section aria-label="Disk usage" className="flex shrink-0 flex-col gap-4">
                <UsageToolbar
                    status={
                        busy
                            ? 'Cleaning…'
                            : reclaimable === null || total === null
                              ? 'Unknown'
                              : `${formatBytes(reclaimable)} of ${formatBytes(total)} reclaimable`
                    }
                    loading={loading}
                    onReload={() => void reload(true)}
                >
                    {canAdminister && (
                        <>
                            <Button
                                type="button"
                                variant="outline"
                                size="sm"
                                aria-label="Clean networks"
                                title="Clean unused networks"
                                onClick={() => setConfirming('networks')}
                                disabled={busy || !usage}
                            >
                                {cleaning?.length === 1 && cleaning[0] === 'networks' ? (
                                    <Loader2 className="animate-spin" />
                                ) : (
                                    <BrushCleaning />
                                )}
                                Networks
                            </Button>
                            <Button
                                type="button"
                                variant="destructive"
                                size="sm"
                                onClick={() => setConfirmingAll(true)}
                                disabled={busy || !report.available}
                            >
                                {cleaning && cleaning.length > 1 ? <Loader2 className="animate-spin" /> : <Trash2 />}
                                Clean all
                            </Button>
                        </>
                    )}
                </UsageToolbar>

                {warning && (
                    <p role="alert" className="flex items-start gap-2 text-xs text-warning">
                        <TriangleAlert aria-hidden className="mt-px size-3.5 shrink-0" />
                        <span className="min-w-0 break-words">{warning}</span>
                    </p>
                )}

                {usage ? (
                    <div className={USAGE_GRID}>
                        {CATEGORIES.map(({ id, title }) => (
                            <UsageCard
                                key={id}
                                title={title}
                                usage={usage[id]}
                                cleaning={cleaning?.length === 1 && cleaning[0] === id}
                                disabled={busy}
                                onClean={canAdminister ? () => setConfirming(id) : undefined}
                            />
                        ))}
                    </div>
                ) : (
                    <TableEmpty
                        className="shrink-0 border-border! bg-card! py-10"
                        icon={<ServerOff className="size-8" strokeWidth={1.5} />}
                        title="Disk usage is not available"
                        hint={report.error ?? 'Docker did not answer on this server.'}
                    />
                )}
            </section>

            <ScheduleCard
                url={url}
                canAdminister={canAdminister}
                settings={report.settings}
                onSaved={(settings) => setReport((current) => current && { ...current, settings })}
            />

            <RecentRuns runs={report.runs} />

            <CleanupDialog
                container={sheet}
                open={confirming !== null}
                onClose={() => setConfirming(null)}
                onConfirm={() => confirming && void clean([confirming])}
                title={`Clean ${TARGETS[asked].label.toLowerCase()}?`}
                description={TARGETS[asked].warning}
                confirmLabel="Clean"
            />
            <CleanAllDialog
                container={sheet}
                open={confirmingAll}
                onClose={() => setConfirmingAll(false)}
                onConfirm={(volumes) => void clean(volumes ? [...CLEAN_ALL_TARGETS, 'volumes'] : CLEAN_ALL_TARGETS)}
            />
        </div>
    );
}

function UsageToolbar({
    status,
    loading,
    onReload,
    children,
}: {
    status: string;
    loading: boolean;
    onReload: () => void;
    children?: ReactNode;
}) {
    return (
        <div className="flex flex-wrap items-center gap-3">
            <div className="flex min-w-0 flex-1 basis-56 flex-col gap-x-3 @xl:flex-row @xl:items-baseline">
                <h3 className="shrink-0 text-sm font-medium text-foreground">Docker disk usage</h3>
                <p aria-live="polite" className="min-w-0 truncate text-xs text-muted-foreground tabular-nums">
                    {status}
                </p>
            </div>
            <div className="flex shrink-0 items-center gap-2">
                <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    className="size-8 text-muted-foreground"
                    aria-label="Refresh disk usage"
                    title="Refresh"
                    onClick={onReload}
                    disabled={loading}
                >
                    <RefreshCw className={cn('size-3.5', loading && 'animate-spin')} />
                </Button>
                {children}
            </div>
        </div>
    );
}

function CleanButton({
    label,
    cleaning,
    disabled,
    onClick,
}: {
    label: string;
    cleaning: boolean;
    disabled: boolean;
    onClick: () => void;
}) {
    return (
        <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            className="text-muted-foreground"
            aria-label={label}
            title={label}
            onClick={onClick}
            disabled={disabled}
        >
            {cleaning ? <Loader2 className="size-3.5 animate-spin" /> : <BrushCleaning className="size-3.5" />}
        </Button>
    );
}

function UsageCard({
    title,
    usage,
    cleaning,
    disabled,
    onClean,
}: {
    title: string;
    usage: DiskUsageCategory;
    cleaning: boolean;
    disabled: boolean;
    onClean?: () => void;
}) {
    const percent = Math.min(100, Math.max(0, usage.reclaimable_percent));
    const [size, unit] = formatBytes(usage.size_bytes).split(' ');

    return (
        <div className={cn(CARD, 'flex min-w-0 flex-col gap-4 p-5')}>
            <div className="flex items-center gap-2 text-muted-foreground">
                <h4 className="min-w-0 flex-1 truncate text-xs">{title}</h4>
                {onClean && (
                    // Negative margins keep the header one text line tall.
                    <span className="-my-1.5 -mr-1.5 flex">
                        <CleanButton
                            label={`Clean ${title.toLowerCase()}`}
                            cleaning={cleaning}
                            disabled={disabled}
                            onClick={onClean}
                        />
                    </span>
                )}
            </div>
            <div className="flex flex-wrap items-baseline justify-between gap-x-3 tabular-nums">
                <p className="text-[28px]/8 font-semibold tracking-[-0.03em] text-foreground">
                    {size}
                    <span className="ml-1 text-base font-medium text-muted-foreground">{unit}</span>
                </p>
                <p className="text-xs text-muted-foreground">
                    {usage.total_count} total · {usage.active_count} active
                </p>
            </div>
            <div className="flex flex-col gap-2">
                <span
                    role="progressbar"
                    aria-label={`${title} reclaimable share`}
                    aria-valuemin={0}
                    aria-valuemax={100}
                    aria-valuenow={Math.round(percent)}
                    className="h-1.5 overflow-hidden rounded-full bg-foreground/[0.07]"
                >
                    <span
                        className="block h-full rounded-full bg-primary transition-[width] duration-300 motion-reduce:transition-none"
                        style={{ width: `${percent}%` }}
                    />
                </span>
                <p className="flex justify-between gap-3 text-[11px] text-muted-foreground tabular-nums">
                    <span className="min-w-0 truncate">{formatBytes(usage.reclaimable_bytes)} reclaimable</span>
                    <span>{Math.round(percent)}%</span>
                </p>
            </div>
        </div>
    );
}

function ScheduleCard({
    url,
    canAdminister,
    settings,
    onSaved,
}: {
    url: string;
    canAdminister: boolean;
    settings: CleanupSettings;
    onSaved: (settings: CleanupSettings) => void;
}) {
    // `null` while untouched, so a refresh shows the server's values without overwriting edits.
    const [draft, setDraft] = useState<SettingsDraft | null>(null);
    const [saving, setSaving] = useState(false);
    const [error, setError] = useState<string | null>(null);
    const form: SettingsDraft = draft ?? settings;
    const dirty =
        draft !== null &&
        (draft.enabled !== settings.enabled ||
            draft.schedule !== settings.schedule ||
            !sameTargets(draft.targets, settings.targets));
    const invalid = cronError(form.schedule) !== null || (form.enabled && form.targets.length === 0);

    const change = (patch: Partial<SettingsDraft>) => {
        setError(null);
        setDraft({ enabled: form.enabled, schedule: form.schedule, targets: form.targets, ...patch });
    };

    const save = async () => {
        setSaving(true);
        setError(null);
        try {
            const response = await request<{ settings: CleanupSettings }>(`${url}/settings`, 'PUT', {
                enabled: form.enabled,
                schedule: form.schedule.trim(),
                targets: form.targets,
            });
            onSaved(response.settings);
            setDraft(null);
            toast.success('Cleanup schedule saved');
        } catch (failure) {
            setError(messageOf(failure));
        } finally {
            setSaving(false);
        }
    };

    const status = settings.last_status && RUN_STATUS[settings.last_status];

    return (
        <form
            className="flex shrink-0 flex-col gap-4"
            onSubmit={(event) => {
                event.preventDefault();
                if (dirty && !invalid && !saving) void save();
            }}
        >
            <div className="flex items-center gap-3">
                <div className="flex min-w-0 flex-1 flex-col gap-x-3 @xl:flex-row @xl:items-baseline">
                    <h3 className="shrink-0 text-sm font-medium text-foreground">Scheduled cleanup</h3>
                    <div className="flex min-w-0 flex-wrap items-center gap-x-2 text-xs text-muted-foreground tabular-nums">
                        {status && <StateDot state={status.state} label={status.label} />}
                        <span title={settings.last_run_at ? fullDate(settings.last_run_at) : undefined}>
                            {settings.last_run_at ? formatWhen(settings.last_run_at) : 'Never run'}
                            {settings.last_reclaimed_bytes !== null &&
                                ` · ${formatBytes(settings.last_reclaimed_bytes)} reclaimed`}
                        </span>
                    </div>
                </div>
                {canAdminister ? (
                    <Switch
                        aria-label="Enable scheduled cleanup"
                        checked={form.enabled}
                        // Switching off hides the fields, so it also drops edits that could block saving.
                        onCheckedChange={(enabled) =>
                            change(
                                enabled
                                    ? { enabled }
                                    : { enabled, schedule: settings.schedule, targets: settings.targets },
                            )
                        }
                    />
                ) : (
                    <StateDot
                        state={settings.enabled ? 'running' : 'stopped'}
                        label={settings.enabled ? 'Enabled' : 'Off'}
                    />
                )}
            </div>

            {canAdminister && (form.enabled || dirty) && (
                <div className={CARD}>
                    {form.enabled && (
                        <div className="grid @2xl:grid-cols-[2fr_3fr]">
                            <div className="flex min-w-0 flex-col gap-2 p-4">
                                <span className="text-xs text-muted-foreground">Schedule</span>
                                <CronScheduleInput
                                    value={form.schedule}
                                    onChange={(schedule) => change({ schedule })}
                                />
                            </div>
                            <fieldset className="min-w-0 border-t border-border/60 p-4 @2xl:border-t-0 @2xl:border-l">
                                <legend className="float-left mb-3 w-full text-xs text-muted-foreground">
                                    What to clean
                                </legend>
                                <div className="clear-both grid grid-cols-[auto_1fr] gap-x-4 @md:grid-cols-2 gap-y-2.5">
                                    {SCHEDULE_TARGETS.map((target) => (
                                        <label
                                            key={target}
                                            className="flex min-w-0 cursor-pointer items-center gap-2 text-xs text-foreground last:col-span-full"
                                        >
                                            <Checkbox
                                                checked={form.targets.includes(target)}
                                                onCheckedChange={(checked) =>
                                                    change({
                                                        targets: checked
                                                            ? [...form.targets, target]
                                                            : form.targets.filter((other) => other !== target),
                                                    })
                                                }
                                            />
                                            {TARGETS[target].label}
                                            {target === 'volumes' && (
                                                <span className="text-[11px] text-warning">Deletes data for good</span>
                                            )}
                                        </label>
                                    ))}
                                </div>
                                {form.targets.length === 0 && (
                                    <p className="mt-2.5 text-[11px] text-destructive">
                                        Pick at least one thing to clean.
                                    </p>
                                )}
                            </fieldset>
                        </div>
                    )}

                    {dirty && (
                        <div className="flex flex-wrap items-center justify-end gap-2 border-border/60 px-4 py-2.5 not-first:border-t">
                            <p
                                role={error ? 'alert' : undefined}
                                className={cn(
                                    'min-w-0 flex-1 text-xs break-words',
                                    error ? 'text-destructive' : 'text-muted-foreground',
                                )}
                            >
                                {error ?? 'Unsaved changes'}
                            </p>
                            <Button
                                type="button"
                                variant="ghost"
                                size="sm"
                                onClick={() => setDraft(null)}
                                disabled={saving}
                            >
                                Discard
                            </Button>
                            <Button type="submit" size="sm" disabled={invalid || saving}>
                                {saving && <Loader2 className="animate-spin" />}
                                Save
                            </Button>
                        </div>
                    )}
                </div>
            )}
        </form>
    );
}

function RecentRuns({ runs }: { runs: CleanupRun[] }) {
    return (
        <section className="flex shrink-0 flex-col gap-4">
            <h3 className="text-sm font-medium text-foreground">Recent cleanup runs</h3>
            <RunsList runs={runs} />
        </section>
    );
}

function RunsList({ runs }: { runs: CleanupRun[] }) {
    if (runs.length === 0) {
        return (
            <TableEmpty
                className="shrink-0 border-border! bg-card! py-10"
                icon={<History className="size-8" strokeWidth={1.5} />}
                title="No cleanup runs yet"
                hint="Manual and scheduled cleanups are listed here."
            />
        );
    }

    return (
        <DataTable
            storageKey="server-cleanup-run-columns"
            className="flex-none! border-border! bg-card!"
            minWidth={0}
            head={
                <>
                    <Th first width={130}>
                        Trigger
                    </Th>
                    <Th icon={<Target className="size-3.5" />} className="@max-2xl:hidden">
                        Targets
                    </Th>
                    <Th width={130}>Status</Th>
                    <Th width={120} icon={<Trash2 className="size-3.5" />} className="@max-2xl:hidden">
                        Reclaimed
                    </Th>
                    <Th className="@max-2xl:hidden">Error</Th>
                    <Th width={120} className="@max-2xl:hidden">
                        When
                    </Th>
                </>
            }
        >
            {runs.map((run) => {
                const targets = run.targets.map((target) => TARGETS[target].short).join(', ');
                const status = RUN_STATUS[run.status];
                const reclaimed = run.status === 'running' ? '—' : formatBytes(run.reclaimed_bytes);
                const tone = run.status === 'failed' ? 'text-destructive' : 'text-warning';
                const note = run.error && (
                    <span className={cn('block truncate text-[11px]', tone)} title={run.error}>
                        {run.error}
                    </span>
                );

                return (
                    <Tr key={run.id}>
                        <Td first height={44}>
                            <span className="min-w-0">
                                <span className="block truncate">{TRIGGER_LABEL[run.trigger]}</span>
                                <span className="block truncate text-[11px] text-muted-foreground @2xl:hidden">
                                    {targets} · {reclaimed} · {formatWhen(run.started_at)}
                                </span>
                                <span className="@2xl:hidden">{note}</span>
                            </span>
                        </Td>
                        <Td muted height={44} className="@max-2xl:hidden">
                            <span className="truncate" title={targets}>
                                {targets}
                            </span>
                        </Td>
                        <Td height={44}>
                            <StateDot state={status.state} label={status.label} />
                        </Td>
                        <Td mono height={44} className="@max-2xl:hidden">
                            {reclaimed}
                        </Td>
                        <Td muted height={44} className="@max-2xl:hidden">
                            {note ?? '—'}
                        </Td>
                        <Td muted height={44} className="@max-2xl:hidden">
                            <span
                                className="truncate"
                                title={[
                                    fullDate(run.started_at),
                                    run.finished_at && `took ${formatDuration(run.started_at, run.finished_at)}`,
                                ]
                                    .filter(Boolean)
                                    .join(' · ')}
                            >
                                {formatWhen(run.started_at)}
                            </span>
                        </Td>
                    </Tr>
                );
            })}
        </DataTable>
    );
}

/** A confirmation that dims and centers over the sheet it was opened from, where `ConfirmDialog` uses the viewport. */
function CleanupDialog({
    container,
    open,
    onClose,
    onConfirm,
    title,
    description,
    confirmLabel,
    children,
}: {
    container: HTMLElement | undefined;
    open: boolean;
    onClose: () => void;
    onConfirm: () => void;
    title: string;
    description: string;
    confirmLabel: string;
    children?: ReactNode;
}) {
    return (
        <DialogPrimitive.Root open={open} onOpenChange={(next) => !next && onClose()}>
            <DialogPrimitive.Portal container={container}>
                {/* Base UI leaves out the backdrop of a nested dialog unless it is forced. */}
                <DialogPrimitive.Backdrop
                    forceRender
                    className={cn('absolute inset-0 z-[60] bg-black/60 backdrop-blur-[1px]', DIALOG_BACKDROP_MOTION)}
                />
                <DialogPrimitive.Popup
                    className={cn(
                        'absolute top-1/2 left-1/2 z-[60] max-h-[calc(100%-2rem)] w-[calc(100%-2rem)] max-w-sm -translate-x-1/2 -translate-y-1/2 overflow-y-auto rounded-xl border border-border bg-card p-6 shadow-2xl outline-none',
                        DIALOG_POPUP_MOTION,
                    )}
                >
                    <DialogPrimitive.Title className="text-base font-semibold text-foreground">
                        {title}
                    </DialogPrimitive.Title>
                    <DialogPrimitive.Description className="mt-1.5 text-xs leading-relaxed text-muted-foreground">
                        {description}
                    </DialogPrimitive.Description>
                    {children}
                    <div className="mt-5 flex justify-end gap-2">
                        <DialogPrimitive.Close className="h-8 cursor-pointer rounded-md border border-border px-3 text-xs font-medium text-foreground transition-colors hover:bg-secondary">
                            Cancel
                        </DialogPrimitive.Close>
                        <button
                            type="button"
                            onClick={() => open && onConfirm()}
                            className="h-8 cursor-pointer rounded-md bg-destructive px-3 text-xs font-medium text-destructive-foreground transition-opacity hover:opacity-90"
                        >
                            {confirmLabel}
                        </button>
                    </div>
                </DialogPrimitive.Popup>
            </DialogPrimitive.Portal>
        </DialogPrimitive.Root>
    );
}

function CleanAllDialog({
    container,
    open,
    onClose,
    onConfirm,
}: {
    container: HTMLElement | undefined;
    open: boolean;
    onClose: () => void;
    onConfirm: (volumes: boolean) => void;
}) {
    const [volumes, setVolumes] = useState(false);
    useEffect(() => {
        if (open) setVolumes(false);
    }, [open]);

    return (
        <CleanupDialog
            container={container}
            open={open}
            onClose={onClose}
            onConfirm={() => onConfirm(volumes)}
            title="Clean all unused Docker data?"
            description="Removes stopped containers, unused images, build cache and unused networks from this server."
            confirmLabel="Clean all"
        >
            <label className="mt-3 flex cursor-pointer items-start gap-2 text-xs">
                <Checkbox checked={volumes} onCheckedChange={setVolumes} />
                <span className="min-w-0 text-foreground">
                    Also delete unused volumes
                    <span className="mt-0.5 block text-[11px] leading-relaxed text-muted-foreground">
                        {TARGETS.volumes.warning}
                    </span>
                </span>
            </label>
        </CleanupDialog>
    );
}

function CleanupSkeleton() {
    const block = cn(CARD, 'animate-pulse');
    const title = 'my-2 h-4 w-40 animate-pulse rounded bg-foreground/[0.06]';

    return (
        <div aria-busy="true" className="@container flex h-full min-h-0 flex-1 flex-col gap-8 overflow-hidden">
            <span className="sr-only">Asking the server for its Docker disk usage…</span>
            <div className="flex shrink-0 flex-col gap-4">
                <div className={title} />
                <div className={USAGE_GRID}>
                    {CATEGORIES.map(({ id }) => (
                        <div key={id} className={cn(block, 'h-38')} />
                    ))}
                </div>
            </div>
            <div className={cn(title, 'shrink-0')} />
            <div className="flex shrink-0 flex-col gap-4">
                <div className={title} />
                <div className={cn(block, 'h-48')} />
            </div>
        </div>
    );
}
