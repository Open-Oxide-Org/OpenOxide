import { Link, router, usePage } from '@inertiajs/react';
import {
    Activity,
    Bell,
    Bot,
    ChevronRight,
    ChevronLeft,
    CircleHelp,
    ClipboardList,
    Clock,
    Database,
    DatabaseBackup,
    FileKey,
    Folder,
    GitBranch,
    Globe,
    KeyRound,
    KeySquare,
    Layers,
    LayoutDashboard,
    Lock,
    MonitorSmartphone,
    PanelLeft,
    PanelLeftOpen,
    Package,
    Plug,
    Rocket,
    Search,
    Server,
    Tags,
    Users,
    Workflow,
    X,
} from 'lucide-react';
import { type ComponentType, Fragment, type ReactElement, type ReactNode, useEffect, useRef, useState } from 'react';
import { HELP_LINKS } from '../lib/helpLinks';
import { useActivePill } from '../lib/useActivePill';
import { CONTEXT_GROUPS, type SidebarContext } from '../lib/pageContextNav';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from './ui/dropdown';
import { Tooltip, TooltipProvider } from './ui/tooltip';
import { type AppVersion, SidebarVersion } from './update/SidebarVersion';
import type { WorkspaceSharedProps } from './workspace/settings-shared';
import { WorkspaceSwitcher } from './workspace/WorkspaceSwitcher';

type Icon = ComponentType<{ className?: string; strokeWidth?: number }>;

interface Item {
    label: string;
    href: string;
    icon: Icon;
    disabled?: boolean;
    requires?: 'panelAdmin';
}

interface Group {
    id: string;
    label: string;
    items: Item[];
    defaultOpen: boolean;
    pinned?: boolean;
}

const GROUPS: Group[] = [
    {
        id: 'workspace',
        label: 'Workspace',
        defaultOpen: true,
        pinned: true,
        items: [
            { label: 'Overview', href: '/overview', icon: LayoutDashboard },
            { label: 'Projects', href: '/projects', icon: Folder },
            { label: 'Deployments', href: '/deployments', icon: Rocket },
            { label: 'Schedules', href: '/schedules', icon: Clock },
            { label: 'Workflows', href: '/workflows', icon: Workflow },
        ],
    },
    {
        id: 'infrastructure',
        label: 'Infrastructure',
        defaultOpen: true,
        items: [
            { label: 'Servers', href: '/servers', icon: Server },
            { label: 'Swarm', href: '/swarm', icon: Layers },
            { label: 'Proxy', href: '/infra', icon: Activity },
            { label: 'Certificates', href: '/certificates', icon: FileKey },
        ],
    },
    {
        id: 'connections',
        label: 'Connections',
        defaultOpen: false,
        items: [
            { label: 'SSH keys', href: '/ssh-keys', icon: KeyRound },
            { label: 'Git', href: '/git-providers', icon: GitBranch },
            { label: 'Vault', href: '/vault-providers', icon: Lock },
            { label: 'AI', href: '/ai', icon: Bot, disabled: true },
            { label: 'Alerts', href: '/notification-channels', icon: Bell },
            { label: 'Registry', href: '/registries', icon: Package },
            { label: 'DNS', href: '/dns-providers', icon: Globe },
            { label: 'Storage', href: '/destinations', icon: Database },
        ],
    },
    {
        id: 'manage',
        label: 'Manage',
        defaultOpen: true,
        items: [
            { label: 'Tags', href: '/tags', icon: Tags },
            { label: 'Audit log', href: '/audit-logs', icon: ClipboardList },
            { label: 'Backups', href: '/settings/panel-backup', icon: DatabaseBackup, requires: 'panelAdmin' },
        ],
    },
    {
        id: 'settings',
        label: 'Settings',
        defaultOpen: false,
        items: [
            { label: 'Sessions', href: '/settings/sessions', icon: MonitorSmartphone },
            { label: 'API tokens', href: '/settings/tokens', icon: KeySquare },
            { label: 'MCP', href: '/settings/mcp', icon: Plug },
            { label: 'Members', href: '/settings/members', icon: Users },
        ],
    },
    ...(import.meta.env.DEV
        ? [
              {
                  id: 'developer',
                  label: 'Developer',
                  defaultOpen: true,
                  items: [{ label: 'SQLite Studio', href: '/dev/db', icon: Database }],
              },
          ]
        : []),
];

const isActive = (path: string, href: string) => path === href || path.startsWith(`${href}/`);

/** Leaves out the pages the user would only get a 403 from. */
function useVisibleGroups() {
    const { isPanelAdmin } = usePage<WorkspaceSharedProps>().props.auth;
    const allowed = {
        panelAdmin: isPanelAdmin,
    };
    return GROUPS.map((group) => ({
        ...group,
        items: group.items.filter((item) => !item.requires || allowed[item.requires]),
    }));
}

const HEADER_BUTTON =
    'flex size-7 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground outline-none transition-colors hover:bg-sidebar-accent/50 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/40';

const ROW =
    'group/item relative flex h-9 w-full items-center gap-2.5 rounded-md px-2 text-[13px] leading-5 outline-none transition-colors duration-150 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/40 md:h-[30px]';
const RAIL = 'justify-center gap-0 px-0';
const QUIET = 'text-muted-foreground hover:bg-sidebar-accent/50 hover:text-foreground';
const rowTone = (active: boolean) => (active ? 'font-medium text-foreground' : QUIET);

/** Rows nested in a group: smaller icons, and the active one lights up its stretch of the guide line. */
const NESTED =
    'mt-0.5 mb-1.5 ml-4 space-y-0.5 border-l border-sidebar-border pl-1.5 [&_svg]:size-3.5 [&_[aria-current=page]]:before:absolute [&_[aria-current=page]]:before:inset-y-1.5 [&_[aria-current=page]]:before:-left-[7px] [&_[aria-current=page]]:before:w-px [&_[aria-current=page]]:before:bg-foreground/70';

function RowIcon({ icon: Icon, active }: { icon: Icon; active: boolean }) {
    return (
        <Icon
            className={`size-4 shrink-0 transition-colors ${active ? 'text-foreground' : 'text-muted-foreground/80 group-hover/item:text-foreground'}`}
            strokeWidth={1.7}
        />
    );
}

function withTip(collapsed: boolean, label: string, node: ReactElement, key?: string) {
    return (
        <Fragment key={key}>
            {collapsed ? (
                <Tooltip content={label} side="right">
                    {node}
                </Tooltip>
            ) : (
                node
            )}
        </Fragment>
    );
}

function Row({
    item,
    active,
    collapsed,
    onNavigate,
}: {
    item: Item;
    active: boolean;
    collapsed: boolean;
    onNavigate?: () => void;
}) {
    const icon = <RowIcon icon={item.icon} active={active} />;
    if (item.disabled) {
        return withTip(
            collapsed,
            `${item.label} (soon)`,
            <div
                aria-disabled="true"
                aria-label={collapsed ? item.label : undefined}
                className={`${ROW} ${collapsed ? RAIL : ''} cursor-not-allowed text-muted-foreground opacity-50 select-none`}
            >
                {icon}
                {!collapsed && <span className="flex-1 truncate">{item.label}</span>}
                {!collapsed && <span className="text-[11px]">Soon</span>}
            </div>,
        );
    }
    return withTip(
        collapsed,
        item.label,
        <Link
            prefetch
            href={item.href}
            onClick={onNavigate}
            aria-current={active ? 'page' : undefined}
            aria-label={collapsed ? item.label : undefined}
            className={`${ROW} ${collapsed ? RAIL : ''} ${rowTone(active)}`}
        >
            {icon}
            {!collapsed && <span className="flex-1 truncate">{item.label}</span>}
        </Link>,
    );
}

function SearchResults({
    groups,
    currentPath,
    onNavigate,
}: {
    groups: Group[];
    currentPath: string;
    onNavigate?: () => void;
}) {
    if (groups.length === 0) {
        return (
            <p role="status" className="px-2 py-6 text-center text-xs text-muted-foreground">
                No pages match
            </p>
        );
    }
    return (
        <>
            {groups.map((group) => (
                <section key={group.id} aria-label={group.label}>
                    <h2 className="flex h-7 items-center px-2 text-xs font-medium text-muted-foreground">
                        {group.label}
                    </h2>
                    <div className="space-y-0.5">
                        {group.items.map((item) => (
                            <Row
                                key={item.href}
                                item={item}
                                active={!item.disabled && isActive(currentPath, item.href)}
                                collapsed={false}
                                onNavigate={onNavigate}
                            />
                        ))}
                    </div>
                </section>
            ))}
        </>
    );
}

const GROUPS_KEY = 'openoxide.sidebarGroups';

type OpenMap = Record<string, boolean>;

function readSaved(): OpenMap {
    try {
        return (JSON.parse(localStorage.getItem(GROUPS_KEY) ?? '{}') as OpenMap | null) ?? {};
    } catch {
        // unreadable storage: fall back to defaults
        return {};
    }
}

const groupOf = (path: string) => GROUPS.find((g) => g.items.some((i) => !i.disabled && isActive(path, i.href)));

function readOpenMap(currentPath: string): OpenMap {
    const saved = readSaved();
    const open: OpenMap = {};
    for (const g of [...GROUPS, ...CONTEXT_GROUPS]) {
        open[g.id] = typeof saved[g.id] === 'boolean' ? saved[g.id] : g.defaultOpen;
    }
    const active = groupOf(currentPath);
    if (active) open[active.id] = true;
    return open;
}

function useGroupsOpen(currentPath: string, sidebarContext: SidebarContext | null) {
    const [open, setOpen] = useState(() => readOpenMap(currentPath));
    // Landing on a page inside a closed group reveals it, without rewriting what the user chose to remember.
    useEffect(() => {
        const group = groupOf(currentPath);
        if (group) setOpen((prev) => (prev[group.id] ? prev : { ...prev, [group.id]: true }));
    }, [currentPath]);
    const activeItem = sidebarContext?.items.find((i) => i.id === sidebarContext.active);
    const activeId = activeItem?.id;
    const activeGroup = activeItem?.group;
    useEffect(() => {
        if (activeGroup) setOpen((prev) => (prev[activeGroup] ? prev : { ...prev, [activeGroup]: true }));
    }, [activeId, activeGroup]);
    const toggle = (id: string) => {
        const next = !open[id];
        setOpen((prev) => ({ ...prev, [id]: next }));
        try {
            localStorage.setItem(GROUPS_KEY, JSON.stringify({ ...readSaved(), [id]: next }));
        } catch {
            // storage unavailable; keep in-memory state only
        }
    };
    return [open, toggle] as const;
}

function GroupSection({
    group,
    open,
    onToggle,
    currentPath,
    onNavigate,
}: {
    group: Group;
    open: boolean;
    onToggle: () => void;
    currentPath: string;
    onNavigate?: () => void;
}) {
    if (group.pinned) open = true;
    const hasActive = group.items.some((i) => !i.disabled && isActive(currentPath, i.href));
    if (group.items.length === 1) {
        return <Row item={group.items[0]} active={hasActive} collapsed={false} onNavigate={onNavigate} />;
    }
    if (group.pinned) {
        return (
            <section aria-label={group.label} className="space-y-0.5 pb-3">
                {group.items.map((item) => (
                    <Row
                        key={item.href}
                        item={item}
                        active={!item.disabled && isActive(currentPath, item.href)}
                        collapsed={false}
                        onNavigate={onNavigate}
                    />
                ))}
            </section>
        );
    }
    return (
        <CollapsibleSection id={group.id} label={group.label} hasActive={hasActive} open={open} onToggle={onToggle}>
            {group.items.map((item) => (
                <Row
                    key={item.href}
                    item={item}
                    active={!item.disabled && isActive(currentPath, item.href)}
                    collapsed={false}
                    onNavigate={onNavigate}
                />
            ))}
        </CollapsibleSection>
    );
}

function CollapsibleSection({
    id,
    label,
    hasActive,
    open,
    onToggle,
    children,
}: {
    id: string;
    label: string;
    hasActive: boolean;
    open: boolean;
    onToggle: () => void;
    children: ReactNode;
}) {
    const bodyId = `sidebar-group-${id}`;
    return (
        <section aria-label={label}>
            <button
                type="button"
                aria-expanded={open}
                aria-controls={bodyId}
                onClick={onToggle}
                className={`${ROW} cursor-pointer text-left font-medium ${hasActive ? 'text-foreground hover:bg-sidebar-accent/50' : QUIET}`}
            >
                <span className="flex size-4 shrink-0 items-center justify-center">
                    <ChevronRight
                        className={`size-3.5 text-muted-foreground/80 transition-[color,rotate] duration-200 ease-out group-hover/item:text-foreground motion-reduce:transition-none ${open ? 'rotate-90' : ''}`}
                        strokeWidth={2}
                    />
                </span>
                <span className="min-w-0 flex-1 truncate">{label}</span>
                {hasActive && !open && (
                    <span aria-hidden="true" className="mr-1 size-1.5 shrink-0 rounded-full bg-foreground/60" />
                )}
            </button>
            <div
                id={bodyId}
                inert={!open}
                className={`grid transition-[grid-template-rows,opacity] duration-200 ease-out motion-reduce:transition-none ${
                    open ? 'grid-rows-[1fr] opacity-100' : 'grid-rows-[0fr] opacity-0'
                }`}
            >
                <div className="min-h-0 overflow-hidden">
                    <div className={NESTED}>{children}</div>
                </div>
            </div>
        </section>
    );
}

/** A page's own items, with those sharing a group folded together where the first of them sits. */
function ContextItems({
    context,
    collapsed,
    open,
    onToggle,
    onNavigate,
}: {
    context: SidebarContext;
    collapsed: boolean;
    open: OpenMap;
    onToggle: (id: string) => void;
    onNavigate?: () => void;
}) {
    const row = (item: SidebarContext['items'][number]) => {
        const active = item.id === context.active;
        return withTip(
            collapsed,
            item.label,
            <button
                type="button"
                aria-current={active ? 'page' : undefined}
                aria-label={collapsed ? item.label : undefined}
                onClick={() => {
                    context.onSelect(item.id);
                    onNavigate?.();
                }}
                className={`${ROW} cursor-pointer ${collapsed ? RAIL : ''} ${rowTone(active)}`}
            >
                <RowIcon icon={item.icon} active={active} />
                {!collapsed && <span className="min-w-0 flex-1 truncate text-left">{item.label}</span>}
            </button>,
            item.id,
        );
    };
    return context.items.map((item) => {
        const group = CONTEXT_GROUPS.find((g) => g.id === item.group);
        if (!group || collapsed) return row(item);
        const members = context.items.filter((i) => i.group === group.id);
        if (members.length === 1) return row(item);
        if (members[0] !== item) return null;
        return (
            <CollapsibleSection
                key={group.id}
                id={group.id}
                label={group.label}
                hasActive={members.some((i) => i.id === context.active)}
                open={open[group.id] ?? group.defaultOpen}
                onToggle={() => onToggle(group.id)}
            >
                {members.map(row)}
            </CollapsibleSection>
        );
    });
}

function HelpMenu({ collapsed }: { collapsed: boolean }) {
    return (
        <DropdownMenu>
            <DropdownMenuTrigger
                aria-label={collapsed ? 'Help and support' : undefined}
                title={collapsed ? 'Help and support' : undefined}
                className={`${ROW} ${QUIET} cursor-pointer data-popup-open:bg-sidebar-accent/50 data-popup-open:text-foreground ${collapsed ? RAIL : ''}`}
            >
                <RowIcon icon={CircleHelp} active={false} />
                {!collapsed && <span className="min-w-0 flex-1 truncate text-left">Help and support</span>}
            </DropdownMenuTrigger>
            <DropdownMenuContent side={collapsed ? 'right' : 'top'} align={collapsed ? 'end' : 'start'}>
                {HELP_LINKS.map(({ label, href, icon: Icon }) => (
                    <DropdownMenuItem key={label} render={<a href={href} target="_blank" rel="noopener noreferrer" />}>
                        <Icon />
                        {label}
                    </DropdownMenuItem>
                ))}
            </DropdownMenuContent>
        </DropdownMenu>
    );
}

export function RedesignedSidebarPanel({
    currentPath,
    sidebarContext,
    onNavigate,
    collapsed = false,
    onToggleCollapsed,
    version,
    onOpenUpdates,
}: {
    currentPath: string;
    sidebarContext: SidebarContext | null;
    onNavigate?: () => void;
    collapsed?: boolean;
    onToggleCollapsed?: () => void;
    version?: AppVersion;
    onOpenUpdates: () => void;
}) {
    const groups = useVisibleGroups();
    const [open, toggleGroup] = useGroupsOpen(currentPath, sidebarContext);
    const [query, setQuery] = useState('');
    const needle = query.trim().toLowerCase();

    const contextKey = sidebarContext ? 'context' : 'main';
    const prevKey = useRef(contextKey);
    const direction = prevKey.current === contextKey ? 'none' : sidebarContext ? 'forward' : 'back';
    const { ref: pillBox, pill } = useActivePill(
        contextKey,
        `${currentPath}|${sidebarContext?.active ?? ''}`,
        `${needle}|${JSON.stringify(open)}`,
        collapsed,
    );
    useEffect(() => {
        prevKey.current = contextKey;
    });

    const inputRef = useRef<HTMLInputElement>(null);
    const [searchOpen, setSearchOpen] = useState(false);
    const matches = needle
        ? groups
              .map((g) => ({
                  ...g,
                  items: g.items.filter((i) => `${g.label} ${i.label}`.toLowerCase().includes(needle)),
              }))
              .filter((g) => g.items.length > 0)
        : [];
    const firstMatch = matches.flatMap((g) => g.items).find((i) => !i.disabled);

    const hasSearch = !sidebarContext;
    const showSearch = hasSearch && !collapsed && (searchOpen || query !== '');
    const revealSearch = () => {
        setSearchOpen(true);
        if (collapsed) onToggleCollapsed?.();
        // Next frame: the input has mounted, and the shell's page-search shortcut has already run.
        requestAnimationFrame(() => {
            inputRef.current?.focus();
            inputRef.current?.select();
        });
    };
    const closeSearch = () => {
        setQuery('');
        setSearchOpen(false);
    };

    useEffect(() => {
        if (!hasSearch) return;
        const onKeyDown = (event: KeyboardEvent) => {
            if (event.key.toLowerCase() !== 'k' || !(event.ctrlKey || event.metaKey)) return;
            if (collapsed && !onToggleCollapsed) return;
            event.preventDefault();
            revealSearch();
        };
        window.addEventListener('keydown', onKeyDown);
        return () => window.removeEventListener('keydown', onKeyDown);
    });

    const showVersion = version && !import.meta.env.DEV;
    // Both paddings centre the icon column 28px from the edge, so icons hold still when the sidebar collapses.
    const pad = collapsed ? 'px-2' : 'px-3';

    return (
        <TooltipProvider delay={0} closeDelay={0}>
            <div
                className={`flex shrink-0 items-center ${collapsed ? 'flex-col gap-0.5 pt-3 pb-1' : 'mt-2 h-12 gap-0.5'} ${pad}`}
            >
                <div className={collapsed ? 'w-full' : 'min-w-0 flex-1'}>
                    <WorkspaceSwitcher compact collapsed={collapsed} onNavigate={onNavigate} />
                </div>
                {hasSearch &&
                    (collapsed ? (
                        onToggleCollapsed &&
                        withTip(
                            true,
                            'Search (Ctrl+K)',
                            <button
                                type="button"
                                onClick={revealSearch}
                                aria-label="Search pages"
                                className={`${ROW} ${RAIL} ${QUIET} cursor-pointer`}
                            >
                                <Search className="size-4 shrink-0" strokeWidth={1.7} />
                            </button>,
                        )
                    ) : (
                        <button
                            type="button"
                            onClick={revealSearch}
                            aria-label="Search pages"
                            aria-expanded={showSearch}
                            title="Search (Ctrl+K)"
                            className={HEADER_BUTTON}
                        >
                            <Search className="size-4" strokeWidth={1.7} />
                        </button>
                    ))}
                {!onToggleCollapsed && onNavigate && (
                    <button
                        type="button"
                        onClick={onNavigate}
                        aria-label="Close navigation"
                        title="Close navigation"
                        className={HEADER_BUTTON}
                    >
                        <PanelLeft className="size-4" strokeWidth={1.7} />
                    </button>
                )}
                {onToggleCollapsed &&
                    (collapsed ? (
                        withTip(
                            true,
                            'Expand sidebar',
                            <button
                                type="button"
                                onClick={onToggleCollapsed}
                                aria-label="Expand sidebar"
                                className={`${ROW} ${RAIL} ${QUIET} cursor-pointer`}
                            >
                                <PanelLeftOpen className="size-4" strokeWidth={1.7} />
                            </button>,
                        )
                    ) : (
                        <button
                            type="button"
                            onClick={onToggleCollapsed}
                            aria-label="Collapse sidebar"
                            title="Collapse sidebar"
                            className={HEADER_BUTTON}
                        >
                            <PanelLeft className="size-4" strokeWidth={1.7} />
                        </button>
                    ))}
                {collapsed && <div aria-hidden="true" className="mt-1 h-px w-5 bg-sidebar-border" />}
            </div>

            {showSearch && (
                <div className="relative mx-3 shrink-0 pb-1">
                    <Search
                        aria-hidden="true"
                        className="pointer-events-none absolute top-4 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground/70"
                        strokeWidth={1.8}
                    />
                    <input
                        ref={inputRef}
                        type="text"
                        role="searchbox"
                        value={query}
                        onChange={(e) => setQuery(e.target.value)}
                        onKeyDown={(e) => {
                            if (e.key === 'Escape') {
                                e.preventDefault();
                                e.stopPropagation();
                                closeSearch();
                            } else if (e.key === 'Enter' && firstMatch) {
                                e.preventDefault();
                                router.visit(firstMatch.href);
                                closeSearch();
                                onNavigate?.();
                            }
                        }}
                        placeholder="Search pages"
                        aria-label="Search pages"
                        autoComplete="off"
                        spellCheck={false}
                        className="h-8 w-full rounded-lg border border-sidebar-border bg-background/40 pr-8 pl-8 text-[13px] text-foreground transition-colors outline-none placeholder:text-muted-foreground/60 hover:border-border focus:border-ring/60 focus:ring-2 focus:ring-ring/25"
                    />
                    <button
                        type="button"
                        aria-label="Close search"
                        onClick={closeSearch}
                        className="absolute top-4 right-1.5 flex size-5 -translate-y-1/2 cursor-pointer items-center justify-center rounded-md text-muted-foreground hover:text-foreground"
                    >
                        <X className="size-3" strokeWidth={2} />
                    </button>
                </div>
            )}

            <div className="relative min-h-0 flex-1 overflow-hidden">
                <nav
                    aria-label="Main"
                    className={`h-full overflow-y-auto overscroll-contain pt-2 pb-6 ${collapsed ? 'no-scrollbar' : ''}`}
                >
                    <div ref={pillBox} key={contextKey} data-direction={direction} className="sidebar-swap relative">
                        <div
                            ref={pill}
                            aria-hidden="true"
                            className="sidebar-pill pointer-events-none absolute top-0 left-0 rounded-md bg-sidebar-accent opacity-0"
                        />
                        {sidebarContext ? (
                            <div className={pad}>
                                {withTip(
                                    collapsed,
                                    `Back to ${sidebarContext.label}`,
                                    <Link
                                        prefetch
                                        href={sidebarContext.backHref}
                                        onClick={onNavigate}
                                        aria-label={`Back to ${sidebarContext.label}`}
                                        className={`${ROW} ${QUIET} ${collapsed ? RAIL : ''}`}
                                    >
                                        <ChevronLeft
                                            className="size-4 shrink-0 transition-transform group-hover/item:-translate-x-0.5"
                                            strokeWidth={1.7}
                                        />
                                        {!collapsed && (
                                            <span className="min-w-0 flex-1 truncate text-left font-medium text-foreground">
                                                {sidebarContext.label}
                                            </span>
                                        )}
                                    </Link>,
                                )}
                                <div className="mt-2 space-y-0.5">
                                    <ContextItems
                                        context={sidebarContext}
                                        collapsed={collapsed}
                                        open={open}
                                        onToggle={toggleGroup}
                                        onNavigate={onNavigate}
                                    />
                                </div>
                            </div>
                        ) : collapsed ? (
                            <div className={pad}>
                                {groups.map((group, i) => (
                                    <div key={group.id} className="space-y-0.5">
                                        {i > 0 && (
                                            <div
                                                aria-hidden="true"
                                                className="mx-auto my-1.5 h-px w-5 bg-sidebar-border"
                                            />
                                        )}
                                        {group.items.map((item) => (
                                            <Row
                                                key={item.href}
                                                item={item}
                                                active={!item.disabled && isActive(currentPath, item.href)}
                                                collapsed
                                                onNavigate={onNavigate}
                                            />
                                        ))}
                                    </div>
                                ))}
                            </div>
                        ) : needle ? (
                            <div className={`space-y-3 ${pad}`}>
                                <SearchResults groups={matches} currentPath={currentPath} onNavigate={onNavigate} />
                            </div>
                        ) : (
                            <div className={`space-y-0.5 ${pad}`}>
                                {groups.map((group) => (
                                    <GroupSection
                                        key={group.id}
                                        group={group}
                                        open={open[group.id] ?? group.defaultOpen}
                                        onToggle={() => toggleGroup(group.id)}
                                        currentPath={currentPath}
                                        onNavigate={onNavigate}
                                    />
                                ))}
                            </div>
                        )}
                    </div>
                </nav>
                <div className="pointer-events-none absolute inset-x-0 bottom-0 h-6 bg-gradient-to-t from-sidebar to-transparent" />
            </div>

            <div className={`shrink-0 pt-1 ${pad} ${showVersion ? 'pb-1' : 'pb-3'}`}>
                <HelpMenu collapsed={collapsed} />
            </div>

            {showVersion && (
                <SidebarVersion
                    version={version}
                    collapsed={collapsed}
                    onOpen={() => {
                        onNavigate?.();
                        onOpenUpdates();
                    }}
                />
            )}
        </TooltipProvider>
    );
}
