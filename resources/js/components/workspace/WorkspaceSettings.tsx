import { router, useForm, usePage } from '@inertiajs/react';
import { Camera, Check, Copy, Loader2, Lock, LogOut, Search, Trash2, X } from 'lucide-react';
import { type ChangeEvent, type CSSProperties, type FormEvent, useEffect, useId, useRef, useState } from 'react';
import { copyText } from '../../lib/clipboard';
import { cn } from '../../lib/utils';
import { fullDate } from '../../lib/deployment-format';
import { toast } from '../../lib/toast';
import {
    canManageWorkspace,
    type SharedWorkspaces,
    type WorkspaceInvitationView,
    type WorkspaceMemberView,
    type WorkspaceRole,
    ROLE_LABEL,
    type WorkspaceSettingsData,
} from '../../types/workspace';
import { ConfirmDialog } from '../ListKit';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { SearchSelect } from '../ui/search-select';
import { TabBar } from '../ui/tab-bar';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '../ui/sheet';
import { WorkspaceBadge, WorkspaceRoleBadge } from './WorkspaceBadge';

const PHOTO_TYPES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp', 'image/bmp'];
const PHOTO_MAX_BYTES = 2 * 1024 * 1024;

const ROLE_OPTIONS = [
    {
        value: 'member',
        label: 'Member',
        detail: 'Uses the workspace’s servers, projects and providers.',
    },
    {
        value: 'admin',
        label: 'Admin',
        detail: 'Also manages members, photo and settings.',
    },
];

const inviteLink = (token: string) => `${window.location.origin}/invitations/${token}`;
const refresh = () => router.reload({ only: ['workspaceSettings'] });

type SharedProps = {
    auth: { user: { id: number }; workspaces: SharedWorkspaces };
};

function Identity({ canManage }: { canManage: boolean }) {
    const { active } = usePage<SharedProps>().props.auth.workspaces;
    const nameId = useId();
    const fileRef = useRef<HTMLInputElement>(null);
    const [uploading, setUploading] = useState(false);
    const { data, setData, patch, processing, errors } = useForm({
        name: active.name,
    });
    const unchanged = data.name.trim() === active.name;

    const saveName = (event: FormEvent) => {
        event.preventDefault();
        if (processing || !data.name.trim() || unchanged) return;
        patch(`/workspaces/${active.id}`, {
            preserveScroll: true,
            onSuccess: refresh,
        });
    };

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
                onSuccess: refresh,
                onStart: () => setUploading(true),
                onFinish: () => setUploading(false),
                onError: (messages) => toast.error(Object.values(messages)[0]),
            },
        );
    };

    const remove = () =>
        router.delete(`/workspaces/${active.id}/photo`, {
            preserveScroll: true,
            onSuccess: refresh,
            onStart: () => setUploading(true),
            onFinish: () => setUploading(false),
        });

    return (
        <>
            <section className="flex items-center gap-5">
                <WorkspaceBadge
                    name={active.name}
                    id={active.id}
                    photoUrl={active.photo_url}
                    className={cn(
                        'size-24 shrink-0 rounded-2xl text-4xl transition-opacity',
                        active.photo_url
                            ? 'drop-shadow-[0_0_1px_rgba(0,0,0,0.45)] drop-shadow-[0_2px_6px_rgba(0,0,0,0.18)] dark:drop-shadow-none'
                            : 'shadow-sm',
                        uploading && 'opacity-40',
                    )}
                />
                <div className="flex min-w-0 flex-1 flex-col gap-3">
                    <div className="min-w-0">
                        <div className="flex items-center gap-2">
                            <h2 className="truncate text-lg leading-tight font-semibold">{active.name}</h2>
                            <WorkspaceRoleBadge role={active.role} />
                        </div>
                        <p className="mt-1 text-xs text-muted-foreground">
                            {canManage
                                ? 'PNG, JPEG, GIF, WebP or BMP · up to 2 MB'
                                : 'Only an owner or admin can change the photo.'}
                        </p>
                    </div>
                    {canManage && (
                        <div className="flex items-center gap-2">
                            <Button
                                type="button"
                                variant="outline"
                                size="sm"
                                disabled={uploading}
                                onClick={() => fileRef.current?.click()}
                            >
                                {uploading ? <Loader2 className="animate-spin" /> : <Camera />}
                                {uploading ? 'Uploading…' : active.photo_url ? 'Change photo' : 'Upload photo'}
                            </Button>
                            {active.photo_url && (
                                <Button
                                    type="button"
                                    variant="ghost"
                                    size="sm"
                                    disabled={uploading}
                                    onClick={remove}
                                    className="text-muted-foreground hover:text-destructive"
                                >
                                    Remove
                                </Button>
                            )}
                        </div>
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
            </section>

            <form onSubmit={saveName} className="overflow-hidden rounded-xl border border-border bg-muted/30">
                <div className="flex flex-col gap-2 p-5">
                    <label htmlFor={nameId} className="text-[13px] font-semibold">
                        Workspace name
                    </label>
                    <div className="relative">
                        <Input
                            id={nameId}
                            value={data.name}
                            onChange={(event) => setData('name', event.target.value)}
                            disabled={!canManage}
                            maxLength={80}
                            aria-invalid={!!errors.name}
                            className={cn('h-9 bg-background text-[13px]', !canManage && 'pr-9')}
                        />
                        {!canManage && (
                            <Lock className="pointer-events-none absolute top-1/2 right-3 size-3.5 -translate-y-1/2 text-muted-foreground" />
                        )}
                    </div>
                    <p className={cn('text-xs', errors.name ? 'text-destructive' : 'text-muted-foreground')}>
                        {errors.name ?? 'Shown in the workspace switcher to everyone who belongs to it.'}
                    </p>
                </div>
                {canManage && (
                    <div className="flex items-center justify-end gap-2 border-t border-border bg-muted/40 px-5 py-3">
                        {!unchanged && (
                            <Button
                                type="button"
                                variant="ghost"
                                size="sm"
                                disabled={processing}
                                onClick={() => setData('name', active.name)}
                            >
                                Reset
                            </Button>
                        )}
                        <Button type="submit" size="sm" disabled={processing || unchanged || !data.name.trim()}>
                            {processing ? 'Saving…' : 'Save changes'}
                        </Button>
                    </div>
                )}
            </form>
        </>
    );
}

const plural = (count: number, noun: string) => `${count} ${noun}${count === 1 ? '' : 's'}`;

const ACCESS_DETAIL: Record<WorkspaceRole, string> = {
    owner: 'Full control, including deleting the workspace',
    admin: 'Manages members, photo and settings',
    member: 'Uses servers, projects and providers',
};

function Overview({ settings }: { settings: WorkspaceSettingsData }) {
    const { active } = usePage<SharedProps>().props.auth.workspaces;
    const rows: { label: string; value: string; hint?: string }[] = [
        { label: 'Type', value: active.is_personal ? 'Personal' : 'Shared' },
        {
            label: 'Your access',
            value: ROLE_LABEL[active.role],
            hint: ACCESS_DETAIL[active.role],
        },
        {
            label: 'Members',
            value: plural(settings.members.length, 'member'),
            hint: canManageWorkspace(active.role)
                ? settings.invitations.length === 0
                    ? 'No invitations pending'
                    : `${plural(settings.invitations.length, 'invitation')} pending`
                : undefined,
        },
        { label: 'Slug', value: active.slug },
    ];

    return (
        <section className="flex flex-col gap-2">
            <h3 className="text-xs font-medium text-muted-foreground">Overview</h3>
            <dl className="divide-y divide-border overflow-hidden rounded-xl border border-border bg-muted/30">
                {rows.map(({ label, value, hint }) => (
                    <div key={label} className="flex items-center justify-between gap-4 px-5 py-3">
                        <dt className="text-[13px] text-muted-foreground">{label}</dt>
                        <dd className="min-w-0 text-right">
                            <p className="truncate text-[13px] font-medium">{value}</p>
                            {hint && <p className="truncate text-xs text-muted-foreground">{hint}</p>}
                        </dd>
                    </div>
                ))}
            </dl>
        </section>
    );
}

function InviteForm({ canGrantAdmin }: { canGrantAdmin: boolean }) {
    const emailId = useId();
    const { data, setData, post, processing, reset, errors } = useForm({
        email: '',
        role: 'member',
    });
    const roles = canGrantAdmin ? ROLE_OPTIONS : ROLE_OPTIONS.slice(0, 1);

    const submit = (event: FormEvent) => {
        event.preventDefault();
        if (processing || !data.email.trim()) return;
        post('/workspace-invitations', {
            preserveScroll: true,
            onSuccess: () => {
                reset();
                refresh();
            },
            onError: (messages) => toast.error(Object.values(messages)[0]),
        });
    };

    return (
        <form onSubmit={submit} className="flex flex-col gap-2 rounded-xl border border-border bg-muted/30 p-4">
            <label htmlFor={emailId} className="text-[13px] font-semibold">
                Invite a teammate
            </label>
            <div className="flex items-center gap-2">
                <Input
                    id={emailId}
                    type="email"
                    value={data.email}
                    onChange={(event) => setData('email', event.target.value)}
                    placeholder="teammate@example.com"
                    aria-invalid={!!errors.email}
                    className="h-9 flex-1 bg-background text-[13px]"
                />
                <SearchSelect
                    aria-label="Invitation role"
                    options={roles}
                    value={data.role}
                    onValueChange={(role) => setData('role', role)}
                    disabled={roles.length === 1}
                    className="w-32 shrink-0"
                />
                <Button type="submit" disabled={processing || !data.email.trim()} className="h-9 shrink-0">
                    {processing ? 'Inviting…' : 'Invite'}
                </Button>
            </div>
            <p className={cn('text-xs', errors.email ? 'text-destructive' : 'text-muted-foreground')}>
                {errors.email ?? 'Creates a link that works only for this email address and expires in 7 days.'}
            </p>
        </form>
    );
}

function MemberAvatar({ member }: { member: WorkspaceMemberView }) {
    return (
        <span
            aria-hidden="true"
            className="flex size-8 shrink-0 items-center justify-center rounded-full text-xs font-semibold text-white"
            style={{ backgroundColor: `hsl(${(member.user_id * 67) % 360} 45% 42%)` }}
        >
            {member.name.charAt(0).toUpperCase()}
        </span>
    );
}

function MemberRow({
    member,
    isSelf,
    canChangeRole,
    canRemove,
    onRemove,
}: {
    member: WorkspaceMemberView;
    isSelf: boolean;
    canChangeRole: boolean;
    canRemove: boolean;
    onRemove: () => void;
}) {
    const changeRole = (role: string) =>
        router.patch(`/workspace-members/${member.id}`, { role }, { preserveScroll: true, onSuccess: refresh });

    return (
        <li className="flex items-center gap-3 rounded-lg px-3 py-2.5 transition-colors hover:bg-muted/50">
            <MemberAvatar member={member} />
            <div className="min-w-0 flex-1">
                <p className="flex items-center gap-2 text-[13px] font-medium">
                    <span className="truncate">{member.name}</span>
                    {isSelf && (
                        <span className="rounded-full bg-foreground/[0.06] px-1.5 py-px text-[10px] font-medium text-muted-foreground">
                            You
                        </span>
                    )}
                </p>
                <p className="truncate text-xs text-muted-foreground">{member.email}</p>
            </div>
            {canChangeRole ? (
                <SearchSelect
                    variant="toolbar"
                    aria-label={`${member.name} role`}
                    options={ROLE_OPTIONS}
                    value={member.role}
                    onValueChange={changeRole}
                />
            ) : (
                <WorkspaceRoleBadge role={member.role} />
            )}
            <span className="flex size-7 shrink-0 items-center justify-center">
                {canRemove && (
                    <button
                        type="button"
                        aria-label={`Remove ${member.name}`}
                        title="Remove member"
                        onClick={onRemove}
                        className="flex size-7 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors outline-none hover:bg-destructive/10 hover:text-destructive focus-visible:ring-2 focus-visible:ring-ring/40"
                    >
                        <Trash2 className="size-3.5" />
                    </button>
                )}
            </span>
        </li>
    );
}

const SEARCH_THRESHOLD = 6;

function Members({
    members,
    manager,
    owner,
    selfId,
    onRemove,
}: {
    members: WorkspaceMemberView[];
    manager: boolean;
    owner: boolean;
    selfId: number;
    onRemove: (member: WorkspaceMemberView) => void;
}) {
    const [query, setQuery] = useState('');
    const searchable = members.length >= SEARCH_THRESHOLD;
    const needle = query.trim().toLowerCase();
    const visible = needle
        ? members.filter((m) => m.name.toLowerCase().includes(needle) || m.email.toLowerCase().includes(needle))
        : members;
    const canActOn = (member: WorkspaceMemberView) =>
        manager && member.role !== 'owner' && member.user_id !== selfId && (owner || member.role === 'member');

    return (
        <div className="flex flex-col gap-6">
            {manager && <InviteForm canGrantAdmin={owner} />}
            <div className="flex flex-col gap-2">
                <div className="flex h-8 items-center justify-between gap-3">
                    <h3 className="text-xs font-medium text-muted-foreground">
                        {members.length} {members.length === 1 ? 'member' : 'members'}
                    </h3>
                    {searchable && (
                        <div className="relative w-48">
                            <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
                            <Input
                                value={query}
                                onChange={(event) => setQuery(event.target.value)}
                                placeholder="Search members"
                                aria-label="Search members"
                                className="h-7 pl-8 text-xs"
                            />
                        </div>
                    )}
                </div>
                {visible.length === 0 ? (
                    <p className="py-8 text-center text-xs text-muted-foreground">No members match “{query}”.</p>
                ) : (
                    <ul className="-mx-3 flex flex-col">
                        {visible.map((member) => (
                            <MemberRow
                                key={member.id}
                                member={member}
                                isSelf={member.user_id === selfId}
                                canChangeRole={owner && canActOn(member)}
                                canRemove={canActOn(member)}
                                onRemove={() => onRemove(member)}
                            />
                        ))}
                    </ul>
                )}
                {!manager && (
                    <p className="pt-2 text-xs text-muted-foreground">Only an owner or admin can change members.</p>
                )}
            </div>
        </div>
    );
}

function expiryLabel(raw: string) {
    const ms = new Date(raw).getTime() - Date.now();
    if (Number.isNaN(ms)) return undefined;
    if (ms <= 0) return 'Expired';
    const days = Math.floor(ms / 86_400_000);
    if (days >= 1) return `Expires in ${days} ${days === 1 ? 'day' : 'days'}`;
    return 'Expires today';
}

function InvitationRow({ invitation }: { invitation: WorkspaceInvitationView }) {
    const [copied, setCopied] = useState(false);
    const timer = useRef<number>(undefined);
    useEffect(() => () => window.clearTimeout(timer.current), []);
    const expiry = expiryLabel(invitation.expires_at);

    const copy = async () => {
        if (!(await copyText(inviteLink(invitation.token)))) return void toast.error('Could not copy the link.');
        toast.success('Invitation link copied.');
        setCopied(true);
        window.clearTimeout(timer.current);
        timer.current = window.setTimeout(() => setCopied(false), 2000);
    };

    return (
        <li className="flex items-center gap-3 rounded-xl border border-border bg-muted/30 px-4 py-3">
            <div className="min-w-0 flex-1">
                <p className="truncate text-[13px] font-medium">{invitation.email}</p>
                <p
                    className={`text-xs ${expiry === 'Expired' ? 'text-destructive' : 'text-muted-foreground'}`}
                    title={fullDate(invitation.expires_at)}
                >
                    {expiry ?? `Expires ${fullDate(invitation.expires_at)}`}
                </p>
            </div>
            <WorkspaceRoleBadge role={invitation.role} />
            <Button variant="outline" size="sm" onClick={copy} className="w-[104px]">
                {copied ? <Check className="text-emerald-500" /> : <Copy />}
                {copied ? 'Copied' : 'Copy link'}
            </Button>
            <button
                type="button"
                aria-label={`Revoke invitation for ${invitation.email}`}
                title="Revoke invitation"
                onClick={() =>
                    router.delete(`/workspace-invitations/${invitation.id}`, {
                        preserveScroll: true,
                        onSuccess: refresh,
                    })
                }
                className="flex size-7 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors outline-none hover:bg-destructive/10 hover:text-destructive focus-visible:ring-2 focus-visible:ring-ring/40"
            >
                <X className="size-4" />
            </button>
        </li>
    );
}

function Invitations({ invitations }: { invitations: WorkspaceInvitationView[] }) {
    if (invitations.length === 0) {
        return (
            <p className="rounded-xl border border-dashed border-border py-12 text-center text-xs text-muted-foreground">
                No pending invitations. Invites you send appear here until they’re accepted.
            </p>
        );
    }

    return (
        <div className="flex flex-col gap-3">
            <p className="text-xs text-muted-foreground">
                Share the link with the person; it only works for their email address.
            </p>
            <ul className="flex flex-col gap-2">
                {invitations.map((invitation) => (
                    <InvitationRow key={invitation.id} invitation={invitation} />
                ))}
            </ul>
        </div>
    );
}

function Skeleton() {
    return (
        <div className="flex animate-pulse flex-col gap-4" aria-busy="true">
            <div className="h-14 w-64 rounded-lg bg-foreground/[0.05]" />
            <div className="h-9 rounded-lg bg-foreground/[0.05]" />
            <div className="h-40 rounded-lg bg-foreground/[0.05]" />
        </div>
    );
}

type TabId = 'general' | 'members' | 'invitations';

/** Photo, name, members, invitations and the danger zone of the active workspace. */
export function WorkspaceSettingsPanel({
    settings,
    pinned = false,
}: {
    settings?: WorkspaceSettingsData;
    /** Keeps the tabs fixed under a separator while only the tab content scrolls (used inside the sheet). */
    pinned?: boolean;
}) {
    const { auth } = usePage<SharedProps>().props;
    const { active } = auth.workspaces;
    const manager = canManageWorkspace(active.role);
    const owner = active.role === 'owner';
    const [tab, setTab] = useState<TabId>('general');
    const [shift, setShift] = useState(0);
    const [removing, setRemoving] = useState<WorkspaceMemberView | null>(null);
    const [deleting, setDeleting] = useState(false);
    const [leaving, setLeaving] = useState(false);

    if (!settings)
        return pinned ? (
            <div className="p-6">
                <Skeleton />
            </div>
        ) : (
            <Skeleton />
        );
    const { members, invitations } = settings;
    const self = members.find((member) => member.user_id === auth.user.id);
    const tabs: { id: TabId; label: string; count?: number }[] = [
        { id: 'general', label: 'General' },
        { id: 'members', label: 'Members', count: members.length },
        ...(manager
            ? [
                  {
                      id: 'invitations' as const,
                      label: 'Invitations',
                      count: invitations.length,
                  },
              ]
            : []),
    ];
    const current = tabs.some((t) => t.id === tab) ? tab : 'general';
    const select = (id: TabId) => {
        setShift(Math.sign(tabs.findIndex((t) => t.id === id) - tabs.findIndex((t) => t.id === current)));
        setTab(id);
    };

    return (
        <div key={active.id} className={cn('flex flex-col gap-6', pinned && 'min-h-0 flex-1 gap-0')}>
            <div className={cn(pinned && 'shrink-0 border-b border-border px-6 pt-1 pb-3')}>
                <TabBar tabs={tabs} current={current} onSelect={select} />
            </div>

            <div className={cn(pinned && 'min-h-0 flex-1 overflow-y-auto px-6 py-6')}>
                <div
                    key={current}
                    className="tab-panel-in flex flex-col gap-6"
                    style={{ '--tab-shift': `${shift * 10}px` } as CSSProperties}
                >
                    {current === 'general' && (
                        <>
                            <Identity canManage={manager} />
                            <Overview settings={settings} />
                            {(!owner || !active.is_personal) && (
                                <section className="flex flex-col gap-2">
                                    <h3 className="text-xs font-medium text-destructive">Danger zone</h3>
                                    <div className="flex items-center justify-between gap-6 rounded-xl border border-destructive/25 bg-destructive/[0.04] p-5">
                                        <div className="min-w-0">
                                            <p className="text-[13px] font-semibold">
                                                {owner ? 'Delete workspace' : 'Leave workspace'}
                                            </p>
                                            <p className="mt-0.5 text-xs text-muted-foreground">
                                                {owner
                                                    ? 'Permanently removes the workspace and its memberships. It must hold no servers or projects first.'
                                                    : 'You will lose access to its servers and projects until someone invites you back.'}
                                            </p>
                                        </div>
                                        <Button
                                            variant="outline"
                                            size="sm"
                                            className="shrink-0 border-destructive/40 bg-background text-destructive hover:bg-destructive/10 hover:text-destructive"
                                            onClick={() => (owner ? setDeleting(true) : setLeaving(true))}
                                        >
                                            {owner ? <Trash2 /> : <LogOut />}
                                            {owner ? 'Delete' : 'Leave'}
                                        </Button>
                                    </div>
                                </section>
                            )}
                        </>
                    )}
                    {current === 'members' && (
                        <Members
                            members={members}
                            manager={manager}
                            owner={owner}
                            selfId={auth.user.id}
                            onRemove={setRemoving}
                        />
                    )}
                    {current === 'invitations' && <Invitations invitations={invitations} />}
                </div>
            </div>

            <ConfirmDialog
                open={leaving}
                onClose={() => setLeaving(false)}
                onConfirm={() => {
                    if (self)
                        router.delete(`/workspace-members/${self.id}`, {
                            onFinish: () => setLeaving(false),
                        });
                }}
                title="Leave workspace"
                description={`You will lose access to "${active.name}" and everything in it.`}
                confirmLabel="Leave"
            />
            <ConfirmDialog
                open={!!removing}
                onClose={() => setRemoving(null)}
                onConfirm={() => {
                    if (removing)
                        router.delete(`/workspace-members/${removing.id}`, {
                            preserveScroll: true,
                            onSuccess: refresh,
                            onFinish: () => setRemoving(null),
                        });
                }}
                title="Remove member"
                description={`${removing?.name} will lose access to this workspace.`}
                confirmLabel="Remove"
            />
            <ConfirmDialog
                open={deleting}
                onClose={() => setDeleting(false)}
                onConfirm={() =>
                    router.delete(`/workspaces/${active.id}`, {
                        onFinish: () => setDeleting(false),
                    })
                }
                title="Delete workspace"
                description={`This permanently removes "${active.name}" and its memberships. This can’t be undone.`}
                typeToConfirm={active.name}
            />
        </div>
    );
}

/** Opened from the workspace switcher; loads the members and invitations when it first opens. */
export function WorkspaceSettingsSheet({
    open,
    onOpenChange,
}: {
    open: boolean;
    onOpenChange: (open: boolean) => void;
}) {
    const props = usePage<SharedProps & { workspaceSettings?: WorkspaceSettingsData }>().props;
    const { active } = props.auth.workspaces;
    const role: WorkspaceRole = active.role;
    // A redirect after a change returns the page without the on-demand props, so keep the last ones until they reload.
    const [loaded, setLoaded] = useState<WorkspaceSettingsData>();
    useEffect(() => {
        if (props.workspaceSettings) setLoaded(props.workspaceSettings);
    }, [props.workspaceSettings]);

    useEffect(() => {
        if (open) refresh();
    }, [open, active.id]);

    return (
        <Sheet open={open} onOpenChange={onOpenChange}>
            <SheetContent className="p-0 sm:data-[side=right]:w-[620px] sm:data-[side=right]:max-w-[calc(100vw-1.5rem)]">
                <SheetHeader className="flex-row items-center gap-3 border-b-0 px-6 pt-5 pb-3 pr-14">
                    <WorkspaceBadge
                        name={active.name}
                        id={active.id}
                        photoUrl={active.photo_url}
                        className="size-9 rounded-lg bg-muted text-sm ring-1 ring-foreground/10"
                    />
                    <div className="min-w-0">
                        <SheetTitle className="flex items-center gap-2 leading-tight">
                            <span className="truncate">{active.name}</span>
                            <WorkspaceRoleBadge role={role} />
                        </SheetTitle>
                        <SheetDescription className="mt-1 text-xs">Workspace settings</SheetDescription>
                    </div>
                </SheetHeader>
                <WorkspaceSettingsPanel pinned settings={props.workspaceSettings ?? loaded} />
            </SheetContent>
        </Sheet>
    );
}
