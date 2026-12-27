import {
    ArrowRight,
    ArrowUpCircle,
    CheckCircle2,
    ChevronDown,
    Layers,
    Loader2,
    MoreVertical,
    Package,
    PackageOpen,
    Plus,
    Power,
    RefreshCw,
    ScrollText,
    ServerOff,
    ShieldAlert,
    TriangleAlert,
    X,
} from 'lucide-react';
import { type ComponentProps, Fragment, type ReactNode, useEffect, useState } from 'react';
import { createPortal } from 'react-dom';
import { formatWhen, fullDate } from '../../../lib/deployment-format';
import { cn } from '../../../lib/utils';
import { ConfirmDialog, FilterMenu, ToolbarButton, ToolbarSearch } from '../../ListKit';
import { allOption, iconOption } from '../../shared/OptionIcons';
import { Button } from '../../ui/button';
import { Checkbox } from '../../ui/checkbox';
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuSeparator,
    DropdownMenuTrigger,
} from '../../ui/dropdown';
import { DataTable, TableEmpty, Td, Th, Tr } from '../../ui/table';
import { useInspection } from '../ServerSections';
import { DotLabel } from '../swarmShared';
import { Segments } from './FirewallControls';
import { InstalledPackages, useInstalledPackages } from './InstalledPackages';
import { InstallPackageSheet } from './InstallPackageSheet';
import { type Category, CATEGORY_ICON, CATEGORY_LABEL, type Family, familyOf, PackageIcon } from './packageFamily';
import { isActive, OPERATION_LABEL, type PackageOperation, PackageRunSheet, usePackageRuns } from './PackageRunSheet';
import { RebootDialog, RebootNotice, type RebootTarget, useReboot } from './RebootControl';

interface PendingUpdate {
    name: string;
    current: string | null;
    available: string;
    repo: string | null;
    security: boolean;
}

interface UpdatesReport {
    manager: string;
    parsed: boolean;
    packages: PendingUpdate[];
    read_only_reason: string | null;
    reboot_required: boolean | null;
}

type View = 'updates' | 'installed';
/** `advisory` is what the distribution flags as a security fix; the rest group packages by what they are. */
type TypeFilter = 'all' | 'advisory' | Category;

const ALL_SOURCES: string = 'all';
/** The most packages one run may name. */
const MAX_SELECTED = 100;

/** The panel's report carries no repository name, so fall back to what the version string says. */
function sourceOf(pkg: PendingUpdate) {
    if (pkg.repo) return pkg.repo;
    const version = pkg.available;
    if (version.includes('ubuntu')) return 'Ubuntu';
    if (/[+~]deb\d/.test(version)) return 'Debian';
    const fedora = /\.fc(\d+)/.exec(version);
    if (fedora) return `Fedora ${fedora[1]}`;
    const enterprise = /\.el(\d+)/.exec(version);
    if (enterprise) return `Enterprise Linux ${enterprise[1]}`;
    return null;
}

/** What an upgrade is likely to disturb. */
function upgradeWarnings(names: string[]) {
    const has = (pattern: RegExp) => names.some((name) => pattern.test(name));
    return [
        has(/^(docker|containerd|moby)/) ? 'Containers may restart.' : null,
        has(/^(linux-image|kernel|systemd|libc6|glibc)/) ? 'A reboot is recommended afterwards.' : null,
    ].filter(Boolean);
}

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

interface SectionProps {
    server: RebootTarget;
    canAdminister: boolean;
    /** Where the page header takes this section's actions. */
    headerSlot: HTMLElement | null;
}

export function UpdatesSection({ active, ...props }: SectionProps & { active: boolean }) {
    const { result, loading, reload } = useInspection<UpdatesReport>(`/servers/${props.server.id}/updates`, active, {
        cached: true,
    });

    if (result === null) {
        return (
            <TableEmpty
                className="appear-late flex-1"
                icon={<Loader2 className="size-8 animate-spin" strokeWidth={1.5} />}
                title="Checking for updates…"
                hint="This can take a few seconds."
            />
        );
    }

    return (
        <UpdatesView
            {...props}
            report={result.state === 'ready' ? result.report : null}
            problem={result.state === 'unavailable' ? result.reason : null}
            loading={loading}
            onReload={reload}
        />
    );
}

interface Upgrade {
    operation: PackageOperation;
    packages: string[];
    title: string;
}

function UpdatesView({
    server,
    canAdminister,
    headerSlot,
    report,
    problem,
    loading,
    onReload,
}: SectionProps & {
    /** Null when the host could not be asked; `problem` then says why. */
    report: UpdatesReport | null;
    problem: string | null;
    loading: boolean;
    onReload: () => void;
}) {
    const [view, setView] = useState<View>('updates');
    const [search, setSearch] = useState('');
    const [type, setType] = useState<TypeFilter>('all');
    const [source, setSource] = useState(ALL_SOURCES);
    const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
    const [upgrade, setUpgrade] = useState<Upgrade | null>(null);
    const [installing, setInstalling] = useState(false);
    const [rebooting, setRebooting] = useState(false);

    const installed = useInstalledPackages(server.id, view === 'installed' ? search : '');
    const refresh = () => {
        onReload();
        installed.reload();
    };
    const runs = usePackageRuns(server.id, refresh);
    const reboot = useReboot(server, refresh);

    const packages = (report?.packages ?? []).map((pkg) => {
        const family = familyOf(pkg.name);
        return { ...pkg, family, category: family?.category ?? 'other', source: sourceOf(pkg) };
    });
    const query = search.trim().toLowerCase();
    const rows = packages.filter(
        (pkg) =>
            (type === 'all' || (type === 'advisory' ? pkg.security : pkg.category === type)) &&
            (source === ALL_SOURCES || pkg.source === source) &&
            `${pkg.name} ${pkg.source ?? ''}`.toLowerCase().includes(query),
    );
    const pending = packages.length;
    const securityCount = packages.filter((pkg) => pkg.security).length;
    const filtered = search !== '' || (view === 'updates' && (type !== 'all' || source !== ALL_SOURCES));

    const canChange = canAdminister && report !== null && report.read_only_reason === null;
    const busy = runs.starting || isActive(runs.run);
    const picked = [...new Set(packages.filter((pkg) => selected.has(pkg.name)).map((pkg) => pkg.name))];
    const pick = (names: string[], on: boolean) =>
        setSelected((current) => {
            const next = new Set(current);
            names.forEach((name) => (on ? next.add(name) : next.delete(name)));
            return next;
        });

    const typeOptions = [
        allOption<TypeFilter>('all', 'All updates', Layers),
        { ...iconOption<TypeFilter>('advisory', 'Security', ShieldAlert, String(securityCount)), inlineDetail: true },
        ...(Object.keys(CATEGORY_LABEL) as Category[]).flatMap((id) => {
            const count = packages.filter((pkg) => pkg.category === id).length;
            return count > 0
                ? [
                      {
                          ...iconOption<TypeFilter>(id, CATEGORY_LABEL[id], CATEGORY_ICON[id], String(count)),
                          inlineDetail: true,
                      },
                  ]
                : [];
        }),
    ];
    const sourceOptions = [
        allOption(ALL_SOURCES, 'All sources', PackageOpen),
        ...[...new Set(packages.flatMap((pkg) => pkg.source ?? []))]
            .sort()
            .map((name) => iconOption(name, name, Package)),
    ];

    return (
        // The negative margin leaves room for focus rings inside the scroll box.
        <div className="@container -m-1 flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-1">
            <RebootNotice control={reboot} />
            <StatusLine
                report={report}
                loading={loading}
                pending={pending}
                shown={view === 'updates' && filtered ? rows.length : null}
                securityCount={securityCount}
                runs={runs}
                onReboot={canAdminister && !reboot.pending ? () => setRebooting(true) : undefined}
            />

            {/* One row when there is room; otherwise search and filters drop to a second line. */}
            <div className="flex shrink-0 flex-wrap items-center gap-2 @3xl:flex-nowrap">
                <Segments<View>
                    label="View"
                    value={view}
                    onChange={setView}
                    className="h-8"
                    buttonClassName="px-2.5 sm:px-3"
                    options={[
                        {
                            value: 'updates',
                            label: <Counted label="Updates" count={report?.parsed ? pending : undefined} />,
                        },
                        { value: 'installed', label: <Counted label="Installed" count={installed.count} /> },
                    ]}
                />
                <div
                    className={cn(
                        'order-last flex min-w-0 basis-full flex-wrap items-center gap-2 @3xl:order-none @3xl:flex-1 @3xl:basis-0 [&>label]:min-w-32 @3xl:[&>label]:basis-32',
                        // The two filters fill a narrow line on their own.
                        view === 'updates' ? '[&>label]:basis-full' : '[&>label]:basis-32',
                    )}
                >
                    <ToolbarSearch
                        value={search}
                        onChange={setSearch}
                        placeholder={view === 'updates' ? 'Search updates…' : 'Search installed packages…'}
                        hint={false}
                    />
                    {view === 'updates' && (
                        <>
                            <FilterMenu title="Type" value={type} options={typeOptions} onChange={setType} searchable />
                            <FilterMenu
                                title="Source"
                                value={source}
                                options={sourceOptions}
                                onChange={setSource}
                                searchable
                            />
                        </>
                    )}
                    {filtered && (
                        <IconButton
                            icon={X}
                            label="Clear filters"
                            onClick={() => {
                                setSearch('');
                                setType('all');
                                setSource(ALL_SOURCES);
                            }}
                        />
                    )}
                </div>
                <div className="ml-auto flex items-center">
                    <IconButton
                        icon={RefreshCw}
                        label="Refresh"
                        spinning={loading || installed.loading}
                        disabled={loading || installed.loading}
                        onClick={refresh}
                    />
                </div>
            </div>

            {headerSlot &&
                createPortal(
                    <HeaderActions
                        canChange={canChange}
                        busy={busy}
                        pending={pending}
                        securityCount={securityCount}
                        selecting={view === 'updates' && picked.length > 0}
                        runs={runs}
                        onInstall={() => setInstalling(true)}
                        onUpgrade={setUpgrade}
                        onReboot={canAdminister ? () => setRebooting(true) : undefined}
                        rebootPending={reboot.pending}
                    />,
                    headerSlot,
                )}

            {view === 'installed' ? (
                <InstalledPackages
                    serverId={server.id}
                    result={installed.result}
                    canChange={canChange}
                    busy={busy}
                    onRemove={(name) => runs.start('remove', [name])}
                />
            ) : report === null ? (
                <TableEmpty
                    icon={<ServerOff className="size-8" strokeWidth={1.5} />}
                    title="Updates could not be checked"
                    hint={problem ?? undefined}
                />
            ) : !report.parsed ? (
                <TableEmpty
                    icon={<PackageOpen className="size-8" strokeWidth={1.5} />}
                    title={`Updates cannot be listed for ${report.manager}`}
                    hint="OpenOxide reads apt, dnf, yum, pacman and zypper."
                />
            ) : pending === 0 ? (
                <TableEmpty
                    icon={<CheckCircle2 className="size-8" strokeWidth={1.5} />}
                    title="Everything is up to date"
                    hint={`${report.manager} has no pending package updates.`}
                />
            ) : rows.length === 0 ? (
                <TableEmpty title="No updates match" hint="Try a different search or filter." />
            ) : (
                <PendingTable
                    rows={rows}
                    // dnf, yum and zypper list only the candidate, so this column would be all dashes.
                    showCurrent={packages.some((pkg) => pkg.current)}
                    selection={canChange ? { selected, picked, pick, clear: () => setSelected(new Set()) } : null}
                    busy={busy}
                    onUpgrade={setUpgrade}
                />
            )}

            <ConfirmDialog
                open={upgrade !== null}
                onClose={() => setUpgrade(null)}
                onConfirm={() => {
                    if (upgrade) runs.start(upgrade.operation, upgrade.packages);
                    setUpgrade(null);
                    setSelected(new Set());
                }}
                title={upgrade?.title ?? ''}
                description="The upgrade runs on the server and cannot be cancelled once it starts."
                confirmLabel="Upgrade"
                tone="default"
            >
                {upgrade &&
                    upgradeWarnings(
                        upgrade.operation === 'upgrade_selected'
                            ? upgrade.packages
                            : packages
                                  .filter((pkg) => upgrade.operation === 'upgrade_all' || pkg.security)
                                  .map((pkg) => pkg.name),
                    ).map((warning) => (
                        <p key={warning} className="mt-3 flex items-center gap-2 text-xs text-foreground">
                            <TriangleAlert aria-hidden className="size-3.5 shrink-0 text-warning" />
                            {warning}
                        </p>
                    ))}
            </ConfirmDialog>
            <InstallPackageSheet
                open={installing}
                onClose={() => setInstalling(false)}
                serverName={server.name}
                manager={report?.manager ?? ''}
                runs={runs}
            />
            <RebootDialog server={server} control={reboot} open={rebooting} onClose={() => setRebooting(false)} />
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

/** What is pending, how fresh that is, and what is running or waiting for a reboot. */
function StatusLine({
    report,
    loading,
    pending,
    shown,
    securityCount,
    runs,
    onReboot,
}: {
    report: UpdatesReport | null;
    loading: boolean;
    pending: number;
    /** Rows left by the filters; null when nothing is filtered. */
    shown: number | null;
    securityCount: number;
    runs: ReturnType<typeof usePackageRuns>;
    onReboot?: () => void;
}) {
    const [checkedAt, setCheckedAt] = useState(() => new Date().toISOString());
    const [, tick] = useState(0);
    useEffect(() => setCheckedAt(new Date().toISOString()), [report]);
    useEffect(() => {
        const timer = window.setInterval(() => tick((count) => count + 1), 60_000);
        return () => window.clearInterval(timer);
    }, []);

    const total = `${pending} pending ${pending === 1 ? 'update' : 'updates'}`;
    const status = !report
        ? 'Updates unavailable'
        : !report.parsed
          ? 'Updates unknown'
          : pending === 0
            ? 'Up to date'
            : shown !== null
              ? `${shown} of ${total}`
              : total;
    const notes: ReactNode[] = [
        report && (
            <span className="font-mono" title="Package manager">
                {report.manager}
            </span>
        ),
        securityCount > 0 && `${securityCount} security`,
        <span title={fullDate(checkedAt)}>
            {loading ? (
                'Checking…'
            ) : (
                <>
                    <span className="max-sm:sr-only">Checked </span>
                    {formatWhen(checkedAt).replace('Just', 'just')}
                </>
            )}
        </span>,
        report?.read_only_reason,
    ].filter(Boolean);

    return (
        <div className="flex min-h-6 shrink-0 flex-wrap items-center gap-x-4 gap-y-2 text-xs/5 text-muted-foreground tabular-nums">
            <p className="flex min-w-0 items-baseline gap-2">
                <span className="flex h-3 items-center">
                    <span
                        aria-hidden
                        className={cn(
                            'size-1.5 shrink-0 rounded-full',
                            !report?.parsed
                                ? 'bg-muted-foreground/40'
                                : pending === 0
                                  ? 'bg-success-solid'
                                  : 'bg-warning-solid',
                        )}
                    />
                </span>
                <span className="min-w-0">
                    <span aria-live="polite" className="font-medium text-foreground">
                        {status}
                    </span>
                    {notes.map((note, index) => (
                        <Fragment key={index}>
                            <span aria-hidden className="mx-1.5 text-muted-foreground/60">
                                ·
                            </span>
                            {note}
                        </Fragment>
                    ))}
                </span>
            </p>
            {runs.run && isActive(runs.run) && (
                <span className="flex items-center gap-2">
                    <Loader2 aria-hidden className="size-3 animate-spin" />
                    <span className="text-foreground">{OPERATION_LABEL[runs.run.operation]}</span>
                    <Button type="button" variant="outline" size="xs" onClick={() => runs.setOpen(true)}>
                        View log
                    </Button>
                </span>
            )}
            {report?.reboot_required && (
                <span className="flex items-center gap-2">
                    <TriangleAlert aria-hidden className="size-3 shrink-0 text-warning" />
                    <span className="text-foreground">Reboot required</span>
                    {onReboot && (
                        <Button type="button" variant="outline" size="xs" onClick={onReboot}>
                            Reboot
                        </Button>
                    )}
                </span>
            )}
        </div>
    );
}

function HeaderActions({
    canChange,
    busy,
    pending,
    securityCount,
    selecting,
    runs,
    onInstall,
    onUpgrade,
    onReboot,
    rebootPending,
}: {
    canChange: boolean;
    busy: boolean;
    pending: number;
    securityCount: number;
    /** Rows are ticked, so the table's own button is the main action. */
    selecting: boolean;
    runs: ReturnType<typeof usePackageRuns>;
    onInstall: () => void;
    onUpgrade: (upgrade: Upgrade) => void;
    onReboot?: () => void;
    rebootPending: boolean;
}) {
    const upgradable = canChange && pending > 0;

    return (
        <>
            {(canChange || onReboot || runs.run) && (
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
                        {canChange && (
                            <DropdownMenuItem
                                className="gap-2 text-xs"
                                disabled={busy}
                                onClick={() => runs.start('refresh')}
                            >
                                <RefreshCw className="size-3.5" /> Refresh package index
                            </DropdownMenuItem>
                        )}
                        {runs.run && (
                            <DropdownMenuItem className="gap-2 text-xs" onClick={() => runs.setOpen(true)}>
                                <ScrollText className="size-3.5" /> Last run log
                            </DropdownMenuItem>
                        )}
                        {onReboot && (
                            <>
                                {(canChange || runs.run) && <DropdownMenuSeparator />}
                                <DropdownMenuItem
                                    variant="destructive"
                                    className="gap-2 text-xs"
                                    disabled={rebootPending}
                                    onClick={onReboot}
                                >
                                    <Power className="size-3.5" /> Reboot server
                                </DropdownMenuItem>
                            </>
                        )}
                    </DropdownMenuContent>
                </DropdownMenu>
            )}
            {canChange && (
                <Button
                    type="button"
                    variant={upgradable ? 'outline' : 'default'}
                    className={cn('h-9 gap-1.5 px-3.5 text-xs font-semibold', upgradable && 'max-sm:w-9 max-sm:px-0')}
                    aria-label="Install package"
                    title={upgradable ? 'Install package' : undefined}
                    disabled={busy}
                    onClick={onInstall}
                >
                    <Plus className="size-3.5" />
                    <span className={cn(upgradable && 'max-sm:hidden')}>Install package</span>
                </Button>
            )}
            {upgradable && (
                <DropdownMenu>
                    <DropdownMenuTrigger
                        render={
                            <Button
                                type="button"
                                variant={selecting ? 'outline' : 'default'}
                                className="h-9 gap-1.5 px-3.5 text-xs font-semibold"
                                disabled={busy}
                            >
                                <ArrowUpCircle className="size-3.5" />
                                Upgrade
                                <ChevronDown className="size-3.5" />
                            </Button>
                        }
                    />
                    <DropdownMenuContent align="end" className="w-52">
                        <DropdownMenuItem
                            className="justify-between text-xs"
                            onClick={() =>
                                onUpgrade({ operation: 'upgrade_all', packages: [], title: 'Upgrade all packages?' })
                            }
                        >
                            All updates
                            <span className="text-muted-foreground tabular-nums">{pending}</span>
                        </DropdownMenuItem>
                        <DropdownMenuItem
                            className="justify-between text-xs"
                            disabled={securityCount === 0}
                            onClick={() =>
                                onUpgrade({
                                    operation: 'upgrade_security',
                                    packages: [],
                                    title: 'Upgrade security updates?',
                                })
                            }
                        >
                            Security only
                            <span className="text-muted-foreground tabular-nums">{securityCount}</span>
                        </DropdownMenuItem>
                    </DropdownMenuContent>
                </DropdownMenu>
            )}
        </>
    );
}

interface Selection {
    selected: ReadonlySet<string>;
    /** The selected packages that are still pending, including any the filters hide. */
    picked: string[];
    pick: (names: string[], on: boolean) => void;
    clear: () => void;
}

function PendingTable({
    rows,
    showCurrent,
    selection,
    busy,
    onUpgrade,
}: {
    rows: (PendingUpdate & { family?: Family; source: string | null })[];
    showCurrent: boolean;
    selection: Selection | null;
    busy: boolean;
    onUpgrade: (upgrade: Upgrade) => void;
}) {
    const picked = selection?.picked ?? [];
    const allPicked = rows.every((pkg) => selection?.selected.has(pkg.name));

    return (
        <DataTable
            // Widths are stored by column position, so each set of columns keeps its own.
            storageKey={`server-show-pending${selection ? '-select' : ''}${showCurrent ? '-current' : ''}`}
            className="min-h-64"
            minWidth={0}
            footer={
                selection &&
                picked.length > 0 && (
                    <div
                        role="group"
                        aria-label="Selected updates"
                        className="flex shrink-0 items-center gap-3 border-t border-border/70 px-4 py-2 text-xs"
                    >
                        <p aria-live="polite" className="min-w-0 flex-1 text-muted-foreground tabular-nums">
                            <span className="font-medium text-foreground">{picked.length} selected</span>
                            {picked.length > MAX_SELECTED && ` · ${MAX_SELECTED} at most`}
                        </p>
                        <Button type="button" variant="ghost" size="sm" onClick={selection.clear}>
                            Clear
                        </Button>
                        <Button
                            type="button"
                            size="sm"
                            disabled={busy || picked.length > MAX_SELECTED}
                            onClick={() =>
                                onUpgrade({
                                    operation: 'upgrade_selected',
                                    packages: picked,
                                    title: `Upgrade ${picked.length} selected?`,
                                })
                            }
                        >
                            Upgrade selected
                        </Button>
                    </div>
                )
            }
            head={
                <>
                    {selection && (
                        <Th
                            width={48}
                            className="px-0! [&>[role=separator]]:hidden [&>span]:justify-center [&>span]:overflow-visible"
                        >
                            <Checkbox
                                aria-label="Select all packages"
                                checked={allPicked}
                                indeterminate={!allPicked && picked.length > 0}
                                onCheckedChange={(on) =>
                                    selection.pick(
                                        rows.map((pkg) => pkg.name),
                                        on,
                                    )
                                }
                            />
                        </Th>
                    )}
                    <Th first={!selection} icon={<Package className="size-3.5" />}>
                        Package
                    </Th>
                    <Th width={130} className="max-sm:w-24!">
                        Type
                    </Th>
                    {showCurrent && (
                        <Th width={200} className="max-lg:hidden">
                            Current
                        </Th>
                    )}
                    <Th width={240} className="max-sm:hidden">
                        Available
                    </Th>
                    <Th width={170} icon={<PackageOpen className="size-3.5" />} className="max-lg:hidden">
                        Source
                    </Th>
                </>
            }
        >
            {rows.map((pkg, index) => (
                <Tr key={`${pkg.name}-${index}`} selected={selection?.selected.has(pkg.name)}>
                    {selection && (
                        <Td height={44} className="justify-center px-0!">
                            <Checkbox
                                aria-label={`Select ${pkg.name}`}
                                checked={selection.selected.has(pkg.name)}
                                onCheckedChange={(on) => selection.pick([pkg.name], on)}
                            />
                        </Td>
                    )}
                    <Td first={!selection} height={44}>
                        <PackageIcon family={pkg.family} />
                        <span className="min-w-0">
                            <span className="block truncate font-mono text-xs" title={pkg.name}>
                                {pkg.name}
                            </span>
                            {/* Narrow screens have no room for the version columns. */}
                            <span className="flex gap-1 font-mono text-[11px] text-muted-foreground lg:hidden">
                                {pkg.current && (
                                    <>
                                        <span className="truncate">{pkg.current}</span>
                                        <span aria-hidden className="sm:hidden">
                                            →
                                        </span>
                                    </>
                                )}
                                <span className="truncate sm:hidden">{pkg.available}</span>
                            </span>
                        </span>
                    </Td>
                    <Td height={44} muted={!pkg.security}>
                        <DotLabel tone={pkg.security ? 'danger' : 'muted'} className="text-xs">
                            {pkg.security ? 'Security' : 'Regular'}
                        </DotLabel>
                    </Td>
                    {showCurrent && (
                        <Td mono muted height={44} className="max-lg:hidden">
                            <span className="truncate" title={pkg.current ?? undefined}>
                                {pkg.current ?? '—'}
                            </span>
                        </Td>
                    )}
                    <Td mono height={44} className="max-sm:hidden">
                        {showCurrent && (
                            <ArrowRight aria-hidden className="size-3.5 shrink-0 text-muted-foreground max-lg:hidden" />
                        )}
                        <span className="truncate" title={pkg.available}>
                            {pkg.available}
                        </span>
                    </Td>
                    <Td muted height={44} className="max-lg:hidden">
                        {pkg.source ?? '—'}
                    </Td>
                </Tr>
            ))}
        </DataTable>
    );
}
