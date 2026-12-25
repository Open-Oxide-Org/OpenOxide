import {
    ArrowRight,
    CheckCircle2,
    Code,
    Container,
    Cpu,
    Database,
    Globe,
    Layers,
    Loader2,
    type LucideIcon,
    Package,
    PackageOpen,
    RefreshCw,
    ServerOff,
    Settings2,
    ShieldCheck,
    Wrench,
    X,
} from 'lucide-react';
import { type ReactNode, useState } from 'react';
import { cn } from '../../../lib/utils';
import { FilterMenu, Toolbar, ToolbarSearch } from '../../ListKit';
import { type Brand, BrandIcon } from '../../shared/BrandIcon';
import { allOption, iconOption } from '../../shared/OptionIcons';
import { Button } from '../../ui/button';
import { DataTable, TableEmpty, Td, Th, Tr } from '../../ui/table';
import { useInspection } from '../ServerSections';

interface PendingUpdate {
    name: string;
    current: string | null;
    available: string;
    repo?: string | null;
}

interface UpdatesReport {
    manager: string;
    parsed: boolean;
    packages: PendingUpdate[];
}

const CATEGORY_LABEL = {
    kernel: 'Kernel',
    system: 'System',
    security: 'Security',
    containers: 'Containers',
    web: 'Web servers',
    database: 'Databases',
    language: 'Languages',
    tools: 'Tools',
    other: 'Other',
} as const;

type Category = keyof typeof CATEGORY_LABEL;
const CATEGORY_ICON: Record<Category, LucideIcon> = {
    kernel: Cpu,
    system: Settings2,
    security: ShieldCheck,
    containers: Container,
    web: Globe,
    database: Database,
    language: Code,
    tools: Wrench,
    other: Package,
};

type CategoryFilter = 'all' | Category;
const ALL_SOURCES: string = 'all';

interface Family {
    /** Package name prefixes, matched with or without a leading `lib`. */
    prefixes: string;
    category: Category;
    icon?: Omit<Brand, 'fallback'>;
}

// First match wins.
const FAMILIES: Family[] = [
    { prefixes: 'docker|containerd|runc', category: 'containers', icon: { slug: 'docker', dark: true } },
    { prefixes: 'linux|kernel', category: 'kernel', icon: { slug: 'linux' } },
    { prefixes: 'openssl|ssl', category: 'security', icon: { slug: 'openssl' } },
    { prefixes: 'openssh|ssh', category: 'security', icon: { slug: 'openbsd' } },
    { prefixes: 'nginx', category: 'web', icon: { slug: 'nginx' } },
    { prefixes: 'caddy', category: 'web', icon: { slug: 'caddy' } },
    { prefixes: 'traefik', category: 'web', icon: { slug: 'traefik' } },
    { prefixes: 'apache|httpd', category: 'web', icon: { slug: 'apache' } },
    { prefixes: 'postgresql|postgres|pq', category: 'database', icon: { slug: 'postgresql' } },
    { prefixes: 'mysql', category: 'database', icon: { slug: 'mysql', dark: true } },
    { prefixes: 'mariadb', category: 'database', icon: { slug: 'mariadb' } },
    { prefixes: 'redis', category: 'database', icon: { slug: 'redis' } },
    { prefixes: 'mongodb|mongo', category: 'database', icon: { slug: 'mongodb', dark: true } },
    { prefixes: 'sqlite', category: 'database', icon: { slug: 'sqlite' } },
    { prefixes: 'python', category: 'language', icon: { slug: 'python' } },
    { prefixes: 'nodejs|node|npm', category: 'language', icon: { slug: 'nodejs' } },
    { prefixes: 'golang|go', category: 'language', icon: { slug: 'go', dark: true } },
    { prefixes: 'rustc|rust|cargo', category: 'language', icon: { slug: 'rust', dark: true } },
    { prefixes: 'php', category: 'language', icon: { slug: 'php', dark: true } },
    { prefixes: 'rubygems|ruby', category: 'language', icon: { slug: 'ruby' } },
    { prefixes: 'openjdk|java', category: 'language', icon: { slug: 'openjdk', mono: true } },
    { prefixes: 'git', category: 'tools', icon: { slug: 'git' } },
    { prefixes: 'curl', category: 'tools', icon: { slug: 'curl' } },
    { prefixes: 'vim', category: 'tools', icon: { slug: 'vim' } },
    { prefixes: 'bash', category: 'system', icon: { slug: 'bash', dark: true } },
    { prefixes: 'glibc|gnutls|gcc|coreutils', category: 'system', icon: { slug: 'gnu' } },
    { prefixes: 'ubuntu', category: 'system', icon: { slug: 'ubuntu' } },
    { prefixes: 'debian', category: 'system', icon: { slug: 'debian' } },
    { prefixes: 'fedora', category: 'system', icon: { slug: 'fedora' } },
    { prefixes: 'systemd|udev|dbus|apt|dpkg|dnf|rpm', category: 'system' },
];

const MATCHERS = FAMILIES.map((family) => ({
    ...family,
    pattern: new RegExp(`^(?:lib)?(?:${family.prefixes})(?![a-z])`),
}));

const familyOf = (name: string) => MATCHERS.find((family) => family.pattern.test(name.toLowerCase()));

// Marks drawn in a dark ink that would sink into a dark surface.
const DARK_INK = new Set(['openssl', 'curl', 'mariadb']);

function PackageIcon({ family }: { family?: Family }) {
    return (
        <span className="flex size-4 shrink-0 items-center justify-center">
            <BrandIcon
                brand={{ ...family?.icon, fallback: Package }}
                className={DARK_INK.has(family?.icon?.slug ?? '') ? 'dark:brightness-200' : undefined}
            />
        </span>
    );
}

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

export function UpdatesSection({ serverId, active }: { serverId: number; active: boolean }) {
    const { result, loading, reload } = useInspection<UpdatesReport>(`/servers/${serverId}/updates`, active);

    if (result === null) {
        return (
            <TableEmpty
                icon={<Loader2 className="size-8 animate-spin" strokeWidth={1.5} />}
                title="Checking for updates…"
                hint="This runs over SSH and can take a few seconds."
            />
        );
    }
    if (result.state === 'unavailable') {
        return (
            <div className="flex flex-col gap-3">
                <UpdatesBar tone="idle" status="Updates unavailable" loading={loading} onReload={reload} />
                <TableEmpty
                    icon={<ServerOff className="size-8" strokeWidth={1.5} />}
                    title="Updates could not be checked"
                    hint={result.reason}
                />
            </div>
        );
    }

    return <UpdatesView report={result.report} loading={loading} onReload={reload} />;
}

const TONE_DOT = {
    ok: 'bg-emerald-500',
    attention: 'bg-amber-500',
    idle: 'bg-muted-foreground/40',
} as const;

/** One frameless line on wide screens; the filters drop below the status when there is no room. */
function UpdatesBar({
    tone,
    status,
    manager,
    loading,
    onReload,
    children,
}: {
    tone: keyof typeof TONE_DOT;
    status: ReactNode;
    manager?: string;
    loading: boolean;
    onReload: () => void;
    children?: ReactNode;
}) {
    return (
        <div className="flex shrink-0 flex-wrap items-center gap-x-6 gap-y-3 xl:flex-nowrap">
            <div className="flex min-w-0 flex-1 items-center gap-2.5 text-sm">
                <span aria-hidden className={cn('size-1.5 shrink-0 rounded-full', TONE_DOT[tone])} />
                <h3 aria-live="polite" className="truncate font-medium text-foreground tabular-nums">
                    {status}
                </h3>
                {manager && (
                    <span className="shrink-0 font-mono text-xs text-muted-foreground" title="Package manager">
                        {manager}
                    </span>
                )}
            </div>
            {children && (
                <div className="order-last w-full min-w-0 xl:order-none xl:w-auto xl:flex-[0_1_44rem]">{children}</div>
            )}
            <Button
                type="button"
                variant="outline"
                size="icon-sm"
                className={cn('size-8', children && 'xl:-ml-4')}
                aria-label="Refresh updates"
                title="Refresh"
                aria-busy={loading}
                onClick={onReload}
                disabled={loading}
            >
                <RefreshCw className={cn('size-3.5', loading && 'animate-spin')} />
            </Button>
        </div>
    );
}

function UpdatesView({ report, loading, onReload }: { report: UpdatesReport; loading: boolean; onReload: () => void }) {
    const [search, setSearch] = useState('');
    const [category, setCategory] = useState<CategoryFilter>('all');
    const [source, setSource] = useState(ALL_SOURCES);

    const packages = report.packages.map((pkg) => {
        const family = familyOf(pkg.name);
        return { ...pkg, family, category: family?.category ?? 'other', source: sourceOf(pkg) };
    });
    const query = search.trim().toLowerCase();
    const rows = packages.filter(
        (pkg) =>
            (category === 'all' || pkg.category === category) &&
            (source === ALL_SOURCES || pkg.source === source) &&
            `${pkg.name} ${pkg.source ?? ''}`.toLowerCase().includes(query),
    );
    const present = (Object.keys(CATEGORY_LABEL) as Category[]).filter((id) =>
        packages.some((pkg) => pkg.category === id),
    );
    const categoryOptions = [
        allOption<CategoryFilter>('all', 'All categories', Layers),
        ...present.map((id) => iconOption<CategoryFilter>(id, CATEGORY_LABEL[id], CATEGORY_ICON[id])),
    ];
    const sources = [...new Set(packages.flatMap((pkg) => pkg.source ?? []))].sort();
    const sourceOptions = [
        allOption(ALL_SOURCES, 'All sources', PackageOpen),
        ...sources.map((name) => iconOption(name, name, Package)),
    ];
    const pending = packages.length;
    // dnf, yum and zypper list only the candidate, so the installed column would be all dashes.
    const installed = packages.some((pkg) => pkg.current);
    const filtered = search !== '' || category !== 'all' || source !== ALL_SOURCES;

    const total = `${pending} pending ${pending === 1 ? 'update' : 'updates'}`;
    const status = !report.parsed
        ? 'Updates unknown'
        : pending === 0
          ? 'Up to date'
          : filtered
            ? `${rows.length} of ${total}`
            : total;

    return (
        <div className="flex min-h-0 flex-1 flex-col gap-3">
            <UpdatesBar
                tone={!report.parsed ? 'idle' : pending === 0 ? 'ok' : 'attention'}
                status={status}
                manager={report.manager}
                loading={loading}
                onReload={onReload}
            >
                {report.parsed && pending > 0 && (
                    <Toolbar>
                        <ToolbarSearch value={search} onChange={setSearch} placeholder="Search packages…" />
                        <FilterMenu
                            title="Category"
                            value={category}
                            options={categoryOptions}
                            onChange={setCategory}
                        />
                        {sources.length > 1 && (
                            <FilterMenu title="Source" value={source} options={sourceOptions} onChange={setSource} />
                        )}
                        {filtered && (
                            <Button
                                type="button"
                                variant="outline"
                                size="icon-sm"
                                className="size-8"
                                aria-label="Clear filters"
                                title="Clear filters"
                                onClick={() => {
                                    setSearch('');
                                    setCategory('all');
                                    setSource(ALL_SOURCES);
                                }}
                            >
                                <X className="size-3.5" />
                            </Button>
                        )}
                    </Toolbar>
                )}
            </UpdatesBar>

            {!report.parsed ? (
                <TableEmpty
                    icon={<PackageOpen className="size-8" strokeWidth={1.5} />}
                    title={`Updates cannot be listed for ${report.manager}`}
                    hint="OpenOxide reads apt, dnf, yum, pacman and zypper."
                />
            ) : pending === 0 ? (
                <TableEmpty
                    icon={<CheckCircle2 className="size-8 text-emerald-500" strokeWidth={1.5} />}
                    title="Everything is up to date"
                    hint={`${report.manager} has no pending package updates.`}
                />
            ) : rows.length === 0 ? (
                <TableEmpty title="No packages match" hint="Try a different search or filter." />
            ) : (
                <DataTable
                    storageKey={installed ? 'server-show-updates' : 'server-show-updates-candidate'}
                    className="min-h-64"
                    minWidth={0}
                    head={
                        <>
                            <Th first icon={<Package className="size-3.5" />}>
                                Package
                            </Th>
                            {installed && (
                                <Th width={200} className="max-md:hidden">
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
                        <Tr key={`${pkg.name}-${index}`}>
                            <Td first height={44}>
                                <PackageIcon family={pkg.family} />
                                <span className="min-w-0">
                                    <span className="block truncate font-mono text-xs" title={pkg.name}>
                                        {pkg.name}
                                    </span>
                                    {/* Narrow screens have no room for a version column. */}
                                    <span className="flex gap-1 font-mono text-[11px] text-muted-foreground sm:hidden">
                                        {pkg.current && (
                                            <>
                                                <span className="truncate">{pkg.current}</span>
                                                <span aria-hidden>→</span>
                                            </>
                                        )}
                                        <span className="truncate text-foreground">{pkg.available}</span>
                                    </span>
                                </span>
                            </Td>
                            {installed && (
                                <Td mono muted height={44} className="max-md:hidden">
                                    <span className="truncate" title={pkg.current ?? undefined}>
                                        {pkg.current ?? '—'}
                                    </span>
                                </Td>
                            )}
                            <Td mono height={44} className="max-sm:hidden">
                                {installed && (
                                    <ArrowRight aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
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
            )}
        </div>
    );
}
