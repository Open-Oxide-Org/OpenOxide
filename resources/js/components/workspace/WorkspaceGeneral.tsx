import { router, useForm, usePage } from '@inertiajs/react';
import { Camera, Check, Loader2, LogOut, Trash2, Undo2 } from 'lucide-react';
import { type ChangeEvent, type FormEvent, useId, useRef, useState } from 'react';
import { toast } from '../../lib/toast';
import { cn } from '../../lib/utils';
import {
    canManageWorkspace,
    ROLE_LABEL,
    type WorkspaceRole,
    type WorkspaceSettingsData,
    type WorkspaceSummary,
} from '../../types/workspace';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { refreshWorkspaceSettings, SettingsSection, type WorkspaceSharedProps } from './settings-shared';
import { WorkspaceBadge, WorkspaceRoleBadge } from './WorkspaceBadge';

const PHOTO_TYPES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp', 'image/bmp'];
const PHOTO_MAX_BYTES = 2 * 1024 * 1024;

const ACCESS_DETAIL: Record<WorkspaceRole, string> = {
    owner: 'Full control, including deleting the workspace',
    admin: 'Manages members, photo and settings',
    member: 'Uses servers, projects and providers',
};

const plural = (count: number, noun: string) => `${count} ${noun}${count === 1 ? '' : 's'}`;

function WorkspaceHero({ active, canManage }: { active: WorkspaceSummary; canManage: boolean }) {
    const fileRef = useRef<HTMLInputElement>(null);
    const [busy, setBusy] = useState(false);
    const label = active.photo_url ? 'Change photo' : 'Upload photo';

    const upload = (event: ChangeEvent<HTMLInputElement>) => {
        const photo = event.target.files?.[0];
        event.target.value = '';
        if (!photo) return;
        if (!PHOTO_TYPES.includes(photo.type)) return void toast.error('Choose a PNG, JPEG, GIF, WebP or BMP image.');
        if (photo.size > PHOTO_MAX_BYTES) return void toast.error('The photo must be 2 MB or smaller.');
        router.post(
            `/workspaces/${active.id}/photo`,
            { photo },
            {
                forceFormData: true,
                preserveScroll: true,
                onSuccess: refreshWorkspaceSettings,
                onStart: () => setBusy(true),
                onFinish: () => setBusy(false),
                onError: (messages) => toast.error(Object.values(messages)[0]),
            },
        );
    };

    const remove = () =>
        router.delete(`/workspaces/${active.id}/photo`, {
            preserveScroll: true,
            onSuccess: refreshWorkspaceSettings,
            onStart: () => setBusy(true),
            onFinish: () => setBusy(false),
        });

    const badge = (
        <WorkspaceBadge
            name={active.name}
            id={active.id}
            photoUrl={active.photo_url}
            className={cn(
                'size-20 rounded-2xl text-3xl transition-opacity',
                active.photo_url && 'bg-muted p-1',
                busy && 'opacity-40',
            )}
        />
    );

    return (
        <div className="flex flex-col items-center pt-2 text-center">
            {canManage ? (
                <button
                    type="button"
                    aria-label={label}
                    title={label}
                    disabled={busy}
                    onClick={() => fileRef.current?.click()}
                    className="group relative shrink-0 cursor-pointer rounded-2xl ring-offset-2 ring-offset-card outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-default"
                >
                    {badge}
                    <span className="absolute -right-1 -bottom-1 flex size-6 items-center justify-center rounded-full bg-muted-solid text-muted-foreground ring-2 ring-card transition-colors group-hover:text-foreground">
                        {busy ? <Loader2 className="size-3 animate-spin" /> : <Camera className="size-3" />}
                    </span>
                </button>
            ) : (
                badge
            )}
            <p
                className="mt-3 w-full truncate text-lg leading-6 font-semibold tracking-[-0.015em] text-foreground"
                title={active.name}
            >
                {active.name}
            </p>
            <WorkspaceRoleBadge role={active.role} className="mt-1.5" />
            <div className="mt-2 flex min-h-7 items-center justify-center gap-1">
                <p className="text-xs text-muted-foreground">
                    {canManage
                        ? 'PNG, JPEG, GIF, WebP or BMP · up to 2 MB'
                        : 'Only an owner or admin can change the photo and name.'}
                </p>
                {canManage && active.photo_url && (
                    <Button
                        type="button"
                        variant="ghost"
                        size="icon"
                        aria-label="Remove photo"
                        title="Remove photo"
                        disabled={busy}
                        onClick={remove}
                        className="size-7 shrink-0 text-muted-foreground hover:bg-destructive/10 hover:text-destructive dark:hover:bg-destructive/10"
                    >
                        <Trash2 className="size-3.5" />
                    </Button>
                )}
            </div>
            <input
                ref={fileRef}
                type="file"
                accept={PHOTO_TYPES.join(',')}
                onChange={upload}
                className="hidden"
                aria-label="Workspace photo"
            />
        </div>
    );
}

function NameForm({ active, canManage }: { active: WorkspaceSummary; canManage: boolean }) {
    const nameId = useId();
    const { data, setData, patch, processing, errors, clearErrors } = useForm({ name: active.name });
    const dirty = data.name.trim() !== active.name;

    const save = (event: FormEvent) => {
        event.preventDefault();
        if (processing || !data.name.trim() || !dirty) return;
        patch(`/workspaces/${active.id}`, { preserveScroll: true, onSuccess: refreshWorkspaceSettings });
    };

    const reset = () => {
        setData('name', active.name);
        clearErrors();
    };

    return (
        <form onSubmit={save} className="space-y-1.5">
            <label htmlFor={nameId} className="block text-[13px] leading-5 font-medium text-foreground">
                Name
            </label>
            <div className="flex items-center gap-1.5">
                <Input
                    id={nameId}
                    value={data.name}
                    onChange={(event) => setData('name', event.target.value)}
                    disabled={!canManage}
                    maxLength={80}
                    aria-invalid={!!errors.name}
                    aria-describedby={errors.name ? `${nameId}-hint ${nameId}-error` : `${nameId}-hint`}
                    className="min-w-0 flex-1"
                />
                {canManage && dirty && (
                    <>
                        <Button
                            type="submit"
                            size="icon"
                            aria-label="Save name"
                            title="Save name"
                            disabled={processing || !data.name.trim()}
                        >
                            {processing ? <Loader2 className="animate-spin" /> : <Check />}
                        </Button>
                        <Button
                            type="button"
                            variant="outline"
                            size="icon"
                            aria-label="Discard change"
                            title="Discard change"
                            disabled={processing}
                            onClick={reset}
                        >
                            <Undo2 />
                        </Button>
                    </>
                )}
            </div>
            <p id={`${nameId}-hint`} className="text-xs text-muted-foreground">
                Visible to members.
            </p>
            {errors.name && (
                <p id={`${nameId}-error`} className="text-xs text-destructive">
                    {errors.name}
                </p>
            )}
        </form>
    );
}

function Overview({ active, settings }: { active: WorkspaceSummary; settings: WorkspaceSettingsData }) {
    const pending = settings.invitations.length;
    const rows: { label: string; value: string; hint?: string }[] = [
        { label: 'Type', value: active.is_personal ? 'Personal' : 'Shared' },
        { label: 'Your access', value: ROLE_LABEL[active.role], hint: ACCESS_DETAIL[active.role] },
        { label: 'Members', value: plural(settings.members.length, 'member') },
        ...(canManageWorkspace(active.role)
            ? [{ label: 'Invitations', value: pending === 0 ? 'None pending' : `${pending} pending` }]
            : []),
        { label: 'Slug', value: active.slug },
    ];

    return (
        <div className="border-t border-border/60 pt-5">
            <SettingsSection title="Overview">
                <dl className="flex flex-col gap-3">
                    {rows.map(({ label, value, hint }) => (
                        <div
                            key={label}
                            className="grid grid-cols-[100px_minmax(0,1fr)] gap-x-4 sm:grid-cols-[130px_minmax(0,1fr)]"
                        >
                            <dt className="text-[13px] leading-5 text-muted-foreground">{label}</dt>
                            <dd className="min-w-0">
                                <p className="truncate text-[13px] leading-5 font-medium" title={value}>
                                    {value}
                                </p>
                                {hint && <p className="text-xs text-muted-foreground">{hint}</p>}
                            </dd>
                        </div>
                    ))}
                </dl>
            </SettingsSection>
        </div>
    );
}

function DangerZone({ owner, onAction }: { owner: boolean; onAction: () => void }) {
    const label = owner ? 'Delete workspace' : 'Leave workspace';
    return (
        <SettingsSection title="Danger zone">
            <div className="flex items-center justify-between gap-4 rounded-xl border border-destructive/25 bg-card p-4">
                <div className="min-w-0">
                    <p className="text-[13px] leading-5 font-medium">{label}</p>
                    <p className="mt-0.5 text-xs text-muted-foreground">
                        {owner
                            ? 'Removes the workspace and its memberships for good. Remove its servers and projects first.'
                            : 'You lose access to its servers and projects until someone invites you back.'}
                    </p>
                </div>
                <Button variant="destructive" size="icon" aria-label={label} title={label} onClick={onAction}>
                    {owner ? <Trash2 /> : <LogOut />}
                </Button>
            </div>
        </SettingsSection>
    );
}

export function WorkspaceGeneral({
    settings,
    onDelete,
    onLeave,
}: {
    settings: WorkspaceSettingsData;
    onDelete: () => void;
    onLeave: () => void;
}) {
    const { active } = usePage<WorkspaceSharedProps>().props.auth.workspaces;
    const canManage = canManageWorkspace(active.role);
    const owner = active.role === 'owner';

    return (
        <>
            <WorkspaceHero active={active} canManage={canManage} />
            <NameForm active={active} canManage={canManage} />
            <Overview active={active} settings={settings} />
            {(!owner || !active.is_personal) && <DangerZone owner={owner} onAction={owner ? onDelete : onLeave} />}
        </>
    );
}
