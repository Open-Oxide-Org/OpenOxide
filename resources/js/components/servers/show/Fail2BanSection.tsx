import {
    Loader2,
    Lock,
    MoreVertical,
    Package,
    Play,
    Plus,
    Power,
    RefreshCw,
    ServerOff,
    ShieldBan,
    ShieldCheck,
    ShieldOff,
    TriangleAlert,
    X,
} from 'lucide-react';
import { type ComponentProps, Fragment, useState } from 'react';
import { createPortal } from 'react-dom';
import { cn } from '../../../lib/utils';
import { ConfirmDialog, FilterMenu, ToolbarButton, ToolbarSearch } from '../../ListKit';
import { allOption, iconOption } from '../../shared/OptionIcons';
import { Button } from '../../ui/button';
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuSeparator,
    DropdownMenuTrigger,
} from '../../ui/dropdown';
import { TableEmpty } from '../../ui/table';
import { useInspection } from '../ServerSections';
import { CopyCommand } from '../SshKeyInstall';
import { BannedTable, type BanRow } from './fail2ban/BannedTable';
import { BanSheet } from './fail2ban/BanSheet';
import { JailSheet } from './fail2ban/JailSheet';
import { JailsTable } from './fail2ban/JailsTable';
import type { Fail2banReport } from './fail2ban/types';
import { useFail2banChanges } from './fail2ban/useFail2banChanges';
import { Segments } from './FirewallControls';
import { isActive, PackageRunSheet, usePackageRuns } from './PackageRunSheet';

interface ServerFacts {
    serverId: number;
    serverName: string;
    canAdminister: boolean;
    /** Where the page header takes this section's primary action. */
    headerSlot: HTMLElement | null;
}

type View = 'banned' | 'jails';

const ALL_JAILS: string = 'all';

/** A file of its own, so an existing jail.local stays as it is. */
const ENABLE_SSH_JAIL =
    "printf '[sshd]\\nenabled = true\\n' | sudo tee /etc/fail2ban/jail.d/sshd.local && sudo fail2ban-client reload";

function IconButton({
    label,
    spinning = false,
    ...props
}: Omit<ComponentProps<typeof ToolbarButton>, 'label'> & { label: string; spinning?: boolean }) {
    return (
        <ToolbarButton
            aria-label={label}
            title={label}
            {...props}
            className={cn(
                'size-8 justify-center p-0 hover:[&>svg]:text-foreground disabled:pointer-events-none disabled:opacity-50',
                spinning && '[&>svg]:animate-spin',
            )}
        />
    );
}

export function Fail2BanSection({ active, ...server }: ServerFacts & { active: boolean }) {
    if (!server.canAdminister) {
        return (
            <TableEmpty
                icon={<Lock className="size-8" strokeWidth={1.5} />}
                title="Owners and admins only"
                hint="Fail2Ban decides who can reach this server."
            />
        );
    }

    return <Fail2BanInspection active={active} server={server} />;
}

function Fail2BanInspection({ active, server }: { active: boolean; server: ServerFacts }) {
    const { result, loading, reload } = useInspection<Fail2banReport>(`/servers/${server.serverId}/fail2ban`, active, {
        cached: true,
    });

    if (result === null) {
        return (
            <TableEmpty
                className="appear-late flex-1"
                icon={<Loader2 className="size-8 animate-spin" strokeWidth={1.5} />}
                title="Asking the server…"
                hint="This can take a few seconds."
            />
        );
    }

    return (
        <Fail2BanView
            server={server}
            report={result.state === 'ready' ? result.report : null}
            problem={result.state === 'unavailable' ? result.reason : null}
            loading={loading}
            onReload={reload}
        />
    );
}

function Fail2BanView({
    server,
    report,
    problem,
    loading,
    onReload,
}: {
    server: ServerFacts;
    /** Null when the host could not be asked; `problem` then says why. */
    report: Fail2banReport | null;
    problem: string | null;
    loading: boolean;
    onReload: () => void;
}) {
    const [view, setView] = useState<View>('banned');
    const [search, setSearch] = useState('');
    const [jail, setJail] = useState(ALL_JAILS);
    /** The jail the ban sheet opens on; null while it is closed. */
    const [banning, setBanning] = useState<string | null>(null);
    const [inspecting, setInspecting] = useState<string | null>(null);
    const [unbanning, setUnbanning] = useState<BanRow | null>(null);
    const [stopping, setStopping] = useState(false);
    const changes = useFail2banChanges(server.serverId, onReload);
    const runs = usePackageRuns(server.serverId, onReload);

    const installing = isActive(runs.run);

    const jails = report?.jails ?? [];
    const running = report?.service === 'running';
    const banned: BanRow[] = jails.flatMap((entry) => entry.banned.map((ban) => ({ ...ban, jail: entry.name })));
    const query = search.trim().toLowerCase();
    const chosen = (name: string) => jail === ALL_JAILS || jail === name;
    const rows = banned.filter((row) => chosen(row.jail) && `${row.ip} ${row.jail}`.toLowerCase().includes(query));
    const jailRows = jails.filter((entry) => chosen(entry.name) && entry.name.toLowerCase().includes(query));
    const filtered = search !== '' || jail !== ALL_JAILS;
    const canBan = running && jails.length > 0;
    const whitelisted = jails.every((entry) => entry.panel_whitelisted);
    const canWhitelist = canBan && (report?.panel_ips.length ?? 0) > 0 && !whitelisted;

    const jailOptions = [
        allOption(ALL_JAILS, 'All jails', ShieldBan),
        ...jails.map((entry) => iconOption(entry.name, entry.name, ShieldBan)),
    ];

    return (
        // The negative margin leaves room for focus rings inside the scroll box.
        <div className="@container -m-1 flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-1">
            <StatusLine
                report={report}
                busy={changes.processing}
                onWhitelist={canWhitelist ? () => changes.send({ kind: 'whitelist' }) : undefined}
            />

            {/* One row when there is room; otherwise search and the filter drop to a second line. */}
            <div className="flex shrink-0 flex-wrap items-center gap-2 @3xl:flex-nowrap">
                <Segments<View>
                    label="View"
                    value={view}
                    onChange={setView}
                    className="h-8"
                    buttonClassName="px-2.5 sm:px-3"
                    options={[
                        {
                            value: 'banned',
                            label: <Counted label="Banned" count={running ? banned.length : undefined} />,
                        },
                        { value: 'jails', label: <Counted label="Jails" count={running ? jails.length : undefined} /> },
                    ]}
                />
                <div className="order-last flex min-w-0 basis-full flex-wrap items-center gap-2 @3xl:order-none @3xl:flex-1 @3xl:basis-0 [&>label]:min-w-32 [&>label]:basis-32">
                    <ToolbarSearch
                        value={search}
                        onChange={setSearch}
                        placeholder={view === 'banned' ? 'Search addresses…' : 'Search jails…'}
                        hint={false}
                    />
                    <FilterMenu title="Jail" value={jail} options={jailOptions} onChange={setJail} searchable />
                    {filtered && (
                        <IconButton
                            icon={X}
                            label="Clear filters"
                            onClick={() => {
                                setSearch('');
                                setJail(ALL_JAILS);
                            }}
                        />
                    )}
                </div>
                <div className="ml-auto flex items-center">
                    <IconButton
                        icon={RefreshCw}
                        label="Refresh"
                        spinning={loading}
                        disabled={loading}
                        onClick={onReload}
                    />
                </div>
            </div>

            {report !== null &&
                report.service !== 'missing' &&
                server.headerSlot &&
                createPortal(
                    <HeaderActions
                        running={running}
                        canBan={canBan}
                        busy={changes.processing}
                        onBan={() => setBanning(jail === ALL_JAILS ? jails[0].name : jail)}
                        onWhitelist={canWhitelist ? () => changes.send({ kind: 'whitelist' }) : undefined}
                        onStart={() => changes.send({ kind: 'running', running: true })}
                        onStop={() => setStopping(true)}
                    />,
                    server.headerSlot,
                )}

            {report === null ? (
                <TableEmpty
                    icon={<ServerOff className="size-8" strokeWidth={1.5} />}
                    title="Fail2Ban could not be read"
                    hint={problem ?? undefined}
                />
            ) : report.service === 'missing' ? (
                <TableEmpty
                    icon={<Package className="size-8" strokeWidth={1.5} />}
                    title="Fail2Ban is not installed"
                    hint={
                        report.installable
                            ? 'It bans addresses that keep failing to sign in. RHEL, Alma and Rocky need EPEL enabled first.'
                            : 'Install the fail2ban package on the server, then refresh. The panel can only do it with apt or dnf.'
                    }
                    action={
                        report.installable && (
                            <Button
                                type="button"
                                size="sm"
                                disabled={runs.starting}
                                onClick={() => (installing ? runs.setOpen(true) : runs.start('install', ['fail2ban']))}
                            >
                                {runs.starting || installing ? <Loader2 className="animate-spin" /> : <Plus />}
                                {installing ? 'View log' : 'Install Fail2Ban'}
                            </Button>
                        )
                    }
                />
            ) : report.service === 'stopped' ? (
                <TableEmpty
                    icon={<ShieldOff className="size-8" strokeWidth={1.5} />}
                    title="Fail2Ban is stopped"
                    hint="Nothing is being banned until it runs."
                    action={
                        <Button
                            type="button"
                            size="sm"
                            disabled={changes.processing}
                            onClick={() => changes.send({ kind: 'running', running: true })}
                        >
                            {changes.processing ? <Loader2 className="animate-spin" /> : <Play />}
                            Start Fail2Ban
                        </Button>
                    }
                />
            ) : jails.length === 0 ? (
                <TableEmpty
                    icon={<ShieldOff className="size-8" strokeWidth={1.5} />}
                    title="No jails enabled"
                    hint="Turn on the SSH jail on the server, then refresh."
                    action={
                        <div className="text-left [&_pre]:break-normal">
                            <CopyCommand command={ENABLE_SSH_JAIL} />
                        </div>
                    }
                />
            ) : view === 'banned' ? (
                <BannedTable rows={rows} total={banned.length} busy={changes.processing} onUnban={setUnbanning} />
            ) : (
                <JailsTable
                    jails={jailRows}
                    total={jails.length}
                    panelKnown={report.panel_ips.length > 0}
                    onOpen={setInspecting}
                    onBan={setBanning}
                />
            )}

            <BanSheet
                open={banning !== null}
                onClose={() => setBanning(null)}
                jails={jails.map((entry) => entry.name)}
                initialJail={banning ?? ''}
                yourIp={report?.your_ip ?? null}
                panelIps={report?.panel_ips ?? []}
                changes={changes}
            />
            <JailSheet serverId={server.serverId} jail={inspecting} onClose={() => setInspecting(null)} />
            <ConfirmDialog
                open={unbanning !== null}
                onClose={() => setUnbanning(null)}
                onConfirm={() => {
                    if (unbanning) changes.send({ kind: 'unban', jail: unbanning.jail, ip: unbanning.ip });
                }}
                title="Unban address"
                confirmLabel="Unban"
                tone="default"
                description={
                    unbanning ? `${unbanning.ip} can reach ${server.serverName} again, jail ${unbanning.jail}.` : ''
                }
            />
            <ConfirmDialog
                open={stopping}
                onClose={() => setStopping(false)}
                onConfirm={() => changes.send({ kind: 'running', running: false })}
                title="Stop Fail2Ban"
                confirmLabel="Stop"
                description={`Every ban on ${server.serverName} is lifted and nothing new is banned until it starts again.`}
            />
            <ConfirmDialog
                open={changes.question !== null}
                onClose={changes.dismiss}
                onConfirm={() => {
                    if (!changes.question) return;
                    const { request } = changes.question;
                    changes.dismiss();
                    changes.send(request, { acknowledged: true });
                }}
                title="Ban this address?"
                confirmLabel="Ban anyway"
                description={changes.question?.message ?? ''}
            />
            <PackageRunSheet runs={runs} />
        </div>
    );
}

function Counted({ label, count }: { label: string; count?: number }) {
    return (
        <>
            <span>{label}</span>{' '}
            {count !== undefined && (
                <span className="font-normal text-muted-foreground tabular-nums">{count.toLocaleString()}</span>
            )}
        </>
    );
}

/** Whether it is running, and a way out when it could ban the panel. */
function StatusLine({
    report,
    busy,
    onWhitelist,
}: {
    report: Fail2banReport | null;
    busy: boolean;
    onWhitelist?: () => void;
}) {
    const running = report?.service === 'running';
    const status = !report
        ? 'fail2ban unavailable'
        : report.service === 'missing'
          ? 'fail2ban not installed'
          : `fail2ban ${running ? 'active' : 'stopped'}`;
    const banned = report?.jails.reduce((sum, jail) => sum + jail.currently_banned, 0) ?? 0;
    const unverified = running && report.jails.length > 0 && report.panel_ips.length === 0;
    const notes = [
        report?.version && `v${report.version}`,
        running && `${report.jails.length} ${report.jails.length === 1 ? 'jail' : 'jails'}`,
        running && `${banned.toLocaleString()} banned`,
    ].filter(Boolean);

    return (
        <div className="flex min-h-6 shrink-0 flex-wrap items-center gap-x-4 gap-y-2 text-xs/5 text-muted-foreground tabular-nums">
            <p className="flex min-w-0 items-baseline gap-2">
                <span className="flex h-3 items-center">
                    <span
                        aria-hidden
                        className={cn(
                            'size-1.5 shrink-0 rounded-full',
                            running ? 'bg-success-solid' : 'bg-muted-foreground/40',
                        )}
                    />
                </span>
                <span className="min-w-0">
                    <span aria-live="polite" className="font-medium text-foreground">
                        {status}
                    </span>
                    {notes.map((note) => (
                        <Fragment key={String(note)}>
                            <span aria-hidden className="mx-1.5 text-muted-foreground/60">
                                ·
                            </span>
                            {note}
                        </Fragment>
                    ))}
                </span>
            </p>
            {(onWhitelist || unverified) && (
                <span className="flex items-center gap-2">
                    <TriangleAlert aria-hidden className="size-3 shrink-0 text-warning" />
                    <span className="text-foreground">
                        {onWhitelist ? 'Panel IP can be banned' : 'Panel IP could not be verified'}
                    </span>
                    {onWhitelist && (
                        <Button
                            type="button"
                            variant="outline"
                            size="xs"
                            title={`Never ban ${report?.panel_ips.join(', ')}`}
                            disabled={busy}
                            onClick={onWhitelist}
                        >
                            Whitelist
                        </Button>
                    )}
                </span>
            )}
        </div>
    );
}

function HeaderActions({
    running,
    canBan,
    busy,
    onBan,
    onWhitelist,
    onStart,
    onStop,
}: {
    running: boolean;
    /** A ban needs a jail to go in. */
    canBan: boolean;
    busy: boolean;
    onBan: () => void;
    onWhitelist?: () => void;
    onStart: () => void;
    onStop: () => void;
}) {
    return (
        <>
            <DropdownMenu>
                <DropdownMenuTrigger
                    render={
                        <Button
                            type="button"
                            variant="outline"
                            size="icon"
                            aria-label="More actions"
                            title="More actions"
                        >
                            <MoreVertical className="size-4" />
                        </Button>
                    }
                />
                <DropdownMenuContent align="end" className="w-52">
                    {onWhitelist && (
                        <>
                            <DropdownMenuItem className="gap-2 text-xs" disabled={busy} onClick={onWhitelist}>
                                <ShieldCheck className="size-3.5" /> Whitelist panel IP
                            </DropdownMenuItem>
                            <DropdownMenuSeparator />
                        </>
                    )}
                    {running ? (
                        <DropdownMenuItem
                            variant="destructive"
                            className="gap-2 text-xs"
                            disabled={busy}
                            onClick={onStop}
                        >
                            <Power className="size-3.5" /> Stop Fail2Ban
                        </DropdownMenuItem>
                    ) : (
                        <DropdownMenuItem className="gap-2 text-xs" disabled={busy} onClick={onStart}>
                            <Play className="size-3.5" /> Start Fail2Ban
                        </DropdownMenuItem>
                    )}
                </DropdownMenuContent>
            </DropdownMenu>
            {running && (
                <Button
                    type="button"
                    className="h-9 gap-1.5 px-3.5 text-xs font-semibold"
                    title={canBan ? undefined : 'Enable a jail first'}
                    disabled={busy || !canBan}
                    onClick={onBan}
                >
                    <Plus className="size-3.5" />
                    Ban IP
                </Button>
            )}
        </>
    );
}
