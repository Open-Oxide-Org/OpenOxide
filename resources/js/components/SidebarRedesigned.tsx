import { Link, router, usePage } from '@inertiajs/react';
import {
    Activity,
    Bell,
    Bot,
    Cable,
    ChevronRight,
    ChevronLeft,
    ClipboardList,
    Clock,
    Code,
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
    Network,
    PanelLeft,
    PanelLeftOpen,
    Package,
    Plug,
    Rocket,
    Search,
    Server,
    Settings,
    ShieldCheck,
    SlidersHorizontal,
    Tags,
    Users,
    Waypoints,
    Workflow,
    X,
} from 'lucide-react';
import { type ComponentType, Fragment, type ReactElement, type ReactNode, useEffect, useRef, useState } from 'react';
import { PRIVATE_NETWORKS_ENABLED } from '../lib/features';
import { useActivePill } from '../lib/useActivePill';
import { CONTEXT_GROUPS, type SidebarContext } from '../lib/pageContextNav';
import { revealScrollbar } from '../lib/revealScrollbar';
import { SidebarDonateCard } from './SidebarDonateCard';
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

interface GroupBase {
    id: string;
    label: string;
    items: Item[];
    defaultOpen: boolean;
}

/** A pinned group shows its items without a header, so only collapsible ones carry an icon. */
type Group = GroupBase & ({ pinned: true } | { pinned?: false; icon: Icon });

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
        icon: Network,
        defaultOpen: true,
        items: [
            { label: 'Servers', href: '/servers', icon: Server },
            { label: 'Swarm', href: '/swarm', icon: Layers },
            ...(PRIVATE_NETWORKS_ENABLED ? [{ label: 'Network', href: '/networks', icon: Waypoints }] : []),
            { label: 'Proxy', href: '/infra', icon: Activity },
            { label: 'Certificates', href: '/certificates', icon: FileKey },
        ],
    },
    {
        id: 'connections',
        label: 'Connections',
        icon: Cable,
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
        icon: SlidersHorizontal,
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
        icon: Settings,
        defaultOpen: false,
        items: [
            { label: 'Security', href: '/settings/two-factor', icon: ShieldCheck },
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
                  icon: Code,
                  defaultOpen: true,
                  items: [
                      { label: 'SQLite Studio', href: '/dev/db', icon: Database, requires: 'panelAdmin' as const },
                      { label: 'Inspector', href: '/dev/inspector', icon: Activity, requires: 'panelAdmin' as const },
                  ],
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
const QUIET = 'text-muted-foreground hover:text-foreground';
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

const SEARCH_SHORTCUT =
    typeof navigator !== 'undefined' && /Mac|iPhone|iPad/.test(navigator.platform) ? '⌘K' : 'Ctrl K';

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
        <CollapsibleSection
            id={group.id}
            label={group.label}
            icon={group.icon}
            hasActive={hasActive}
            open={open}
            onToggle={onToggle}
        >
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
    icon,
    hasActive,
    open,
    onToggle,
    children,
}: {
    id: string;
    label: string;
    icon: Icon;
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
                className={`${ROW} cursor-pointer text-left font-medium ${hasActive ? 'text-foreground' : QUIET}`}
            >
                <RowIcon icon={icon} active={hasActive} />
                <span className="min-w-0 flex-1 truncate">{label}</span>
                {hasActive && !open && (
                    <span aria-hidden="true" className="size-1.5 shrink-0 rounded-full bg-foreground/60" />
                )}
                <ChevronRight
                    aria-hidden="true"
                    className={`size-3.5 shrink-0 text-muted-foreground/80 transition-[color,rotate] duration-200 ease-out group-hover/item:text-foreground motion-reduce:transition-none ${open ? 'rotate-90' : ''}`}
                    strokeWidth={2}
                />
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
                icon={group.icon}
                hasActive={members.some((i) => i.id === context.active)}
                open={open[group.id] ?? group.defaultOpen}
                onToggle={() => onToggle(group.id)}
            >
                {members.map(row)}
            </CollapsibleSection>
        );
    });
}

/** Which edges of a scroller still hide content, so only those get a fade. */
function useScrollEdges(contentKey: string) {
    const ref = useRef<HTMLElement>(null);
    const [edges, setEdges] = useState({ top: false, bottom: false });
    useEffect(() => {
        const el = ref.current;
        if (!el) return;
        const update = () => {
            const top = el.scrollTop > 0;
            const bottom = el.scrollTop + el.clientHeight < el.scrollHeight - 1;
            setEdges((prev) => (prev.top === top && prev.bottom === bottom ? prev : { top, bottom }));
        };
        const observer = new ResizeObserver(update);
        observer.observe(el);
        if (el.firstElementChild) observer.observe(el.firstElementChild);
        el.addEventListener('scroll', update, { passive: true });
        return () => {
            observer.disconnect();
            el.removeEventListener('scroll', update);
        };
    }, [contentKey]);
    return [ref, edges] as const;
}

const SCROLL_FADE =
    'pointer-events-none absolute inset-x-0 h-10 from-sidebar via-sidebar/70 to-transparent transition-opacity duration-200 motion-reduce:transition-none';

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

    const [navRef, edges] = useScrollEdges(contextKey);

    const inputRef = useRef<HTMLInputElement>(null);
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
    const focusSearch = () => {
        if (collapsed) onToggleCollapsed?.();
        // Next frame: the input has mounted, and the shell's page-search shortcut has already run.
        requestAnimationFrame(() => {
            inputRef.current?.focus();
            inputRef.current?.select();
        });
    };

    useEffect(() => {
        if (!hasSearch) return;
        const onKeyDown = (event: KeyboardEvent) => {
            if (event.key.toLowerCase() !== 'k' || !(event.ctrlKey || event.metaKey)) return;
            if (collapsed && !onToggleCollapsed) return;
            event.preventDefault();
            focusSearch();
        };
        window.addEventListener('keydown', onKeyDown);
        return () => window.removeEventListener('keydown', onKeyDown);
    });

    const showVersion = version && !import.meta.env.DEV;
    // Both paddings centre the icon column 28px from the edge, so icons hold still when the sidebar collapses.
    const pad = collapsed ? 'px-2' : 'px-3';

    return (
        <TooltipProvider delay={0} closeDelay={0}>
            {/* The 9px offset is the page panel's margin and border, which puts this row on the top bar's centre line. */}
            <div
                className={`mt-[9px] flex h-12 shrink-0 items-center gap-2 ${collapsed ? 'justify-center' : 'justify-between'} ${pad}`}
            >
                <div className={collapsed ? '' : 'min-w-0 flex-1'}>
                    <WorkspaceSwitcher collapsed={collapsed} onNavigate={onNavigate} />
                </div>
                {!collapsed && onToggleCollapsed && (
                    <button
                        type="button"
                        onClick={onToggleCollapsed}
                        aria-label="Collapse sidebar"
                        title="Collapse sidebar"
                        className={HEADER_BUTTON}
                    >
                        <PanelLeft className="size-4" strokeWidth={1.7} />
                    </button>
                )}
                {!onToggleCollapsed && onNavigate && (
                    <button
                        type="button"
                        onClick={onNavigate}
                        aria-label="Close navigation"
                        title="Close navigation"
                        className={HEADER_BUTTON}
                    >
                        <X className="size-4" strokeWidth={1.7} />
                    </button>
                )}
            </div>

            {collapsed && onToggleCollapsed && (
                <div className={`flex shrink-0 flex-col items-center gap-0.5 pb-1 ${pad}`}>
                    {withTip(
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
                    )}
                    {hasSearch &&
                        withTip(
                            true,
                            `Search pages (${SEARCH_SHORTCUT})`,
                            <button
                                type="button"
                                onClick={focusSearch}
                                aria-label="Search pages"
                                className={`${ROW} ${RAIL} ${QUIET} cursor-pointer`}
                            >
                                <Search className="size-4" strokeWidth={1.7} />
                            </button>,
                        )}
                    <div aria-hidden="true" className="mt-1 h-px w-5 bg-sidebar-border" />
                </div>
            )}

            {hasSearch && !collapsed && (
                <div className={`group/search relative shrink-0 pt-1 pb-1.5 ${pad}`}>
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
                                setQuery('');
                                e.currentTarget.blur();
                            } else if (e.key === 'Enter' && firstMatch) {
                                e.preventDefault();
                                router.visit(firstMatch.href);
                                setQuery('');
                                e.currentTarget.blur();
                                onNavigate?.();
                            }
                        }}
                        placeholder="Search"
                        aria-label="Search pages"
                        aria-keyshortcuts="Control+K Meta+K"
                        autoComplete="off"
                        spellCheck={false}
                        className="block h-9 w-full rounded-lg border border-sidebar-border bg-transparent pr-14 pl-[33px] text-[13px] text-foreground transition-colors outline-none placeholder:text-muted-foreground hover:border-input focus:border-ring/60 focus:ring-2 focus:ring-ring/25 md:h-8"
                    />
                    <div className="pointer-events-none absolute inset-x-3 top-1 flex h-9 items-center justify-between pr-2.5 pl-2 md:h-8">
                        <Search
                            aria-hidden="true"
                            className="size-4 text-muted-foreground/80 transition-colors group-hover/search:text-foreground"
                            strokeWidth={1.7}
                        />
                        {query ? (
                            <button
                                type="button"
                                aria-label="Clear search"
                                title="Clear search"
                                onClick={() => {
                                    setQuery('');
                                    inputRef.current?.focus();
                                }}
                                className="pointer-events-auto flex size-5 cursor-pointer items-center justify-center rounded text-muted-foreground outline-none transition-colors hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/40"
                            >
                                <X className="size-3.5" strokeWidth={1.7} />
                            </button>
                        ) : (
                            <kbd
                                aria-hidden="true"
                                className="hidden font-sans text-[11px] text-muted-foreground/80 group-focus-within/search:hidden md:block"
                            >
                                {SEARCH_SHORTCUT}
                            </kbd>
                        )}
                    </div>
                </div>
            )}

            <div className="relative min-h-0 flex-1 overflow-hidden">
                <nav
                    ref={navRef}
                    aria-label="Main"
                    onScroll={revealScrollbar}
                    className={`h-full overflow-y-auto overscroll-contain pt-2 pb-6 ${collapsed ? 'no-scrollbar' : 'scrollbar-while-scrolling'}`}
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
                                    `Back to ${sidebarContext.backLabel}`,
                                    <Link
                                        prefetch
                                        href={sidebarContext.backHref}
                                        onClick={onNavigate}
                                        aria-label={`Back to ${sidebarContext.backLabel}`}
                                        className={`${ROW} ${QUIET} ${collapsed ? RAIL : ''}`}
                                    >
                                        <ChevronLeft
                                            className="size-4 shrink-0 transition-transform group-hover/item:-translate-x-0.5"
                                            strokeWidth={1.7}
                                        />
                                        {!collapsed && (
                                            <span className="min-w-0 flex-1 truncate text-left font-medium text-foreground">
                                                Back to {sidebarContext.backLabel}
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
                <div
                    aria-hidden="true"
                    data-scroll-fade="top"
                    className={`${SCROLL_FADE} top-0 bg-gradient-to-b ${edges.top ? 'opacity-100' : 'opacity-0'}`}
                />
                <div
                    aria-hidden="true"
                    data-scroll-fade="bottom"
                    className={`${SCROLL_FADE} bottom-0 bg-gradient-to-t ${edges.bottom ? 'opacity-100' : 'opacity-0'}`}
                />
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

            <SidebarDonateCard collapsed={collapsed} />
        </TooltipProvider>
    );
}
