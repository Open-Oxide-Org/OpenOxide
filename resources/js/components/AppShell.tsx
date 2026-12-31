import { AccountSheet } from './account/AccountSheet';
import type { AccountUser } from './account/AccountForms';
import { UserAvatar } from './shared/UserAvatar';
import { Link, router, usePage } from '@inertiajs/react';
import {
    ArrowUpRight,
    Check,
    ChevronsUpDown,
    CircleCheckIcon,
    InfoIcon,
    Loader2Icon,
    MonitorSmartphone,
    PanelLeft,
    LogOut,
    OctagonXIcon,
    Palette,
    TriangleAlertIcon,
    User,
} from 'lucide-react';
import { Fragment, type ReactNode, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Toaster } from 'sonner';
import { useDashboardPresence } from '../hooks/useDashboardPresence';
import { DashboardRealtimeConnected, useDashboardRealtime } from '../hooks/useDashboardRealtime';
import { AVATAR_RING } from '../lib/avatarRing';
import { useDarkMode } from '../lib/appearance';
import { HELP_LINKS } from '../lib/helpLinks';
import { type SidebarContext, usePageContext } from '../lib/pageContextNav';
import { dismissToast, toast } from '../lib/toast';
import { cn } from '../lib/utils';
import { RedesignedSidebarPanel } from './SidebarRedesigned';
import { NotificationInbox } from './NotificationInbox';
import { AppearanceSheet } from './AppearanceSheet';
import { AppearanceButton, ModeToggle } from './ThemeMenu';
import { ForceDeleteDialog, type UnreachableDelete } from './ForceDeleteDialog';
import type { AppVersion } from './update/SidebarVersion';
import { UpdateSheet } from './update/UpdateSheet';
import { useSystemUpdate } from './update/useSystemUpdate';
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuSeparator,
    DropdownMenuTrigger,
} from './ui/dropdown';
import { Sheet, SheetContent, SheetTitle } from './ui/sheet';

function CrumbSwitcher({
    label,
    icon,
    options,
}: {
    label: string;
    icon?: ReactNode;
    options: { label: string; href: string; icon?: ReactNode; current: boolean }[];
}) {
    return (
        <DropdownMenu>
            <DropdownMenuTrigger className="-mx-1.5 flex min-w-0 cursor-pointer items-center gap-1.5 rounded-md px-1.5 py-1 transition-colors outline-none hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring/50 aria-expanded:bg-accent">
                {icon}
                <span className="truncate">{label}</span>
                <ChevronsUpDown aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
            </DropdownMenuTrigger>
            <DropdownMenuContent className="max-w-[min(18rem,calc(100vw-2rem))]">
                {options.map((option) => (
                    <DropdownMenuItem
                        key={option.href}
                        aria-current={option.current ? 'page' : undefined}
                        className={cn(option.current && 'bg-accent/70')}
                        onClick={() => !option.current && router.visit(option.href)}
                    >
                        {option.icon}
                        <span className="min-w-0 flex-1 truncate">{option.label}</span>
                        {option.current && <Check aria-hidden />}
                    </DropdownMenuItem>
                ))}
            </DropdownMenuContent>
        </DropdownMenu>
    );
}

interface SharedProps {
    [key: string]: unknown;
    status?: string | null;
    unreachableDelete?: UnreachableDelete | null;
    appVersion?: AppVersion;
    auth?: {
        user?: AccountUser | null;
    };
}

const PAGE_TITLES: [href: string, title: string][] = [
    ['/overview', 'Overview'],
    ['/projects', 'Projects'],
    ['/deployments', 'Deployments'],
    ['/schedules', 'Schedules'],
    ['/workflows', 'Workflows'],
    ['/servers', 'Servers'],
    ['/swarm', 'Swarm'],
    ['/networks', 'Network'],
    ['/infra', 'Proxy'],
    ['/registries', 'Registry'],
    ['/certificates', 'Certificates'],
    ['/dns-providers', 'DNS'],
    ['/dns-zones', 'DNS'],
    ['/destinations', 'Storage'],
    ['/ssh-keys', 'SSH keys'],
    ['/git-providers', 'Git'],
    ['/vault-providers', 'Vault'],
    ['/ai', 'AI'],
    ['/notification-channels', 'Alerts'],
    ['/tags', 'Tags'],
    ['/audit-logs', 'Audit log'],
    ...(import.meta.env.DEV
        ? ([
              ['/dev/db', 'SQLite Studio'],
              ['/dev/inspector', 'Inspector'],
          ] satisfies [string, string][])
        : []),
    ['/settings/two-factor', 'Security'],
    ['/settings/sessions', 'Sessions'],
    ['/settings/tokens', 'API tokens'],
    ['/settings/mcp', 'MCP'],
    ['/settings/members', 'Members'],
    ['/settings/panel-backup', 'Backups'],
];

const isActivePath = (currentPath: string, href: string) => currentPath === href || currentPath.startsWith(`${href}/`);

const SIDEBAR_KEY = 'openoxide.sidebarCollapsed';

// Every user menu row shares one height, icon column and muted icon, so labels line up and lead.
const USER_MENU_ROW =
    'flex h-8 items-center gap-2.5 px-2.5 py-0 text-[13px] [&_svg]:stroke-[1.6] [&_svg]:text-muted-foreground focus:[&_svg]:text-foreground';

const SEARCH_SELECTOR = 'input[data-page-search]';

function focusPageSearch() {
    document.querySelector<HTMLInputElement>(SEARCH_SELECTOR)?.focus();
}

export function AppShell({ title, actions, children }: { title?: string; actions?: ReactNode; children: ReactNode }) {
    const { url, props } = usePage<SharedProps>();
    const currentPath = url.split('?')[0];
    const resolvedTitle = title ?? PAGE_TITLES.find(([href]) => isActivePath(currentPath, href))?.[1] ?? 'OpenOxide';
    const user = props.auth?.user;
    const realtimeConnected = useDashboardRealtime(user?.id);
    const onlineCount = useDashboardPresence(user?.id);
    const dark = useDarkMode();
    const pageContext = usePageContext();
    const sidebarContext: SidebarContext | null = pageContext && 'items' in pageContext ? pageContext : null;
    const [accountOpen, setAccountOpen] = useState(false);
    const [appearanceOpen, setAppearanceOpen] = useState(false);
    const version = props.appVersion;
    const update = useSystemUpdate(!!user && !!version);
    const [navOpen, setNavOpen] = useState(false);
    const [collapsed, setCollapsed] = useState(() => {
        try {
            return localStorage.getItem(SIDEBAR_KEY) === '1';
        } catch {
            return false;
        }
    });
    const panel = useRef<HTMLDivElement>(null);
    const slideFrom = useRef<DOMRect | null>(null);
    const toggleCollapsed = () => {
        slideFrom.current = panel.current?.getBoundingClientRect() ?? null;
        setCollapsed((prev) => {
            try {
                localStorage.setItem(SIDEBAR_KEY, prev ? '0' : '1');
            } catch {
                // storage unavailable; keep in-memory state only
            }
            return !prev;
        });
    };
    // The sidebar changes width in one step and the page slides over it: animating the width would lay out the page every frame.
    useLayoutEffect(() => {
        const el = panel.current;
        const from = slideFrom.current;
        slideFrom.current = null;
        if (!el || !from || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
        const to = el.getBoundingClientRect();
        if (from.left === to.left) return;
        const release = () => {
            el.style.flex = '';
            el.style.width = '';
        };
        // Expanding keeps the wide layout until the slide ends, so no gap opens on the right.
        if (from.width > to.width) {
            el.style.flex = 'none';
            el.style.width = `${from.width}px`;
        }
        const slide = el.animate([{ transform: `translateX(${from.left - to.left}px)` }, { transform: 'none' }], {
            duration: 200,
            easing: 'cubic-bezier(0.22, 1, 0.36, 1)',
        });
        slide.onfinish = release;
        return () => {
            slide.onfinish = null;
            slide.cancel();
            release();
        };
    }, [collapsed]);
    const lastStatusRef = useRef<string | null>(null);

    // A new action may answer with the same message as the last one, which should show again.
    useEffect(
        () =>
            router.on('start', (event) => {
                if (event.detail.visit.method !== 'get') lastStatusRef.current = null;
            }),
        [],
    );

    useEffect(() => {
        const status = props.status;
        if (!status || status === lastStatusRef.current) return;
        lastStatusRef.current = status;
        if (/failed|error/i.test(status)) {
            toast.error(status);
        } else if (/panel only/i.test(status)) {
            toast.warning(status);
        } else {
            toast.success(status);
        }
    }, [props]);

    useEffect(() => {
        const onKeyDown = (e: KeyboardEvent) => {
            if (!(e.metaKey || e.ctrlKey) || e.altKey || e.shiftKey || e.key.toLowerCase() !== 'k') return;
            e.preventDefault();
            focusPageSearch();
        };
        window.addEventListener('keydown', onKeyDown);
        return () => window.removeEventListener('keydown', onKeyDown);
    }, []);

    const logout = () => {
        router.post('/logout');
    };

    const displayName = user?.name || user?.email?.split('@')[0] || 'User';

    return (
        <div className="relative flex h-dvh overflow-clip bg-sidebar text-foreground">
            <aside
                className={`relative hidden min-h-0 shrink-0 flex-col bg-sidebar md:flex ${collapsed ? 'w-14' : 'w-64'}`}
            >
                <RedesignedSidebarPanel
                    currentPath={currentPath}
                    sidebarContext={sidebarContext}
                    collapsed={collapsed}
                    onToggleCollapsed={toggleCollapsed}
                    version={version}
                    onOpenUpdates={() => update.setOpen(true)}
                />
            </aside>

            {/* Main content */}
            <div
                ref={panel}
                className="relative m-2 flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden rounded-2xl border border-border/70 bg-background md:ml-0"
            >
                <header className="flex h-12 shrink-0 items-center justify-between gap-3 border-b border-border bg-background/95 px-4 backdrop-blur sm:px-6">
                    <div className="flex min-w-0 flex-1 items-center gap-2">
                        <button
                            type="button"
                            aria-label="Open navigation"
                            onClick={() => setNavOpen(true)}
                            className="-ml-2 flex size-8 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground md:hidden"
                        >
                            <PanelLeft className="size-4" strokeWidth={1.7} />
                        </button>
                        {pageContext?.breadcrumbs?.length ? (
                            <nav
                                aria-label="Breadcrumb"
                                className="flex min-w-0 items-center gap-1.5 text-sm text-muted-foreground sm:gap-2"
                            >
                                {pageContext.breadcrumbs.map((crumb, i, all) => {
                                    // A phone has no room for the way here beside a switcher.
                                    const aside = i < all.length - 1 && (all.at(-1)?.options?.length ?? 0) > 1;
                                    return (
                                        <Fragment key={`${i}-${crumb.label}`}>
                                            {i > 0 && (
                                                <span
                                                    aria-hidden="true"
                                                    className={cn(
                                                        'shrink-0',
                                                        (all.at(-1)?.options?.length ?? 0) > 1 && 'max-sm:hidden',
                                                    )}
                                                >
                                                    /
                                                </span>
                                            )}
                                            {crumb.href && i < all.length - 1 ? (
                                                <Link
                                                    prefetch
                                                    href={crumb.href}
                                                    className={cn(
                                                        'truncate transition-colors hover:text-foreground',
                                                        aside && 'max-sm:hidden',
                                                    )}
                                                >
                                                    {crumb.label}
                                                </Link>
                                            ) : (
                                                <h1 className="flex min-w-0 items-center gap-1.5 font-medium text-foreground">
                                                    {crumb.options && crumb.options.length > 1 ? (
                                                        <CrumbSwitcher {...crumb} options={crumb.options} />
                                                    ) : (
                                                        <>
                                                            {crumb.icon}
                                                            <span className="truncate">{crumb.label}</span>
                                                        </>
                                                    )}
                                                </h1>
                                            )}
                                        </Fragment>
                                    );
                                })}
                            </nav>
                        ) : (
                            <h1 className="truncate text-sm font-medium text-foreground">{resolvedTitle}</h1>
                        )}
                    </div>
                    <div className="flex shrink-0 items-center justify-end gap-2">
                        {actions}
                        <div className="flex shrink-0 items-center gap-0.5">
                            <ModeToggle />
                            <AppearanceButton onClick={() => setAppearanceOpen(true)} />
                            <NotificationInbox live={realtimeConnected} />
                            <DropdownMenu>
                                <DropdownMenuTrigger
                                    aria-label="Open user menu"
                                    className="group/avatar -mr-[3px] ml-1.5 flex size-8 cursor-pointer items-center justify-center rounded-full outline-none"
                                >
                                    <span
                                        className={cn(
                                            AVATAR_RING,
                                            'group-hover/avatar:outline-foreground/35 group-focus-visible/avatar:outline-2 group-focus-visible/avatar:outline-ring/60 group-aria-expanded/avatar:outline-foreground/35',
                                        )}
                                    >
                                        <UserAvatar avatar={user?.avatar_url} size="xs" />
                                    </span>
                                </DropdownMenuTrigger>
                                <DropdownMenuContent align="end" sideOffset={6} className="w-64">
                                    <div className="px-2.5 pt-1.5 pb-2">
                                        <p className="truncate text-[13px] leading-5 font-medium">{displayName}</p>
                                        <p className="truncate text-xs leading-4 text-muted-foreground">
                                            {user?.email}
                                        </p>
                                    </div>
                                    <DropdownMenuSeparator />
                                    <DropdownMenuItem className={USER_MENU_ROW} onClick={() => setAccountOpen(true)}>
                                        <User />
                                        Account
                                    </DropdownMenuItem>
                                    <DropdownMenuItem className={USER_MENU_ROW} onClick={() => setAppearanceOpen(true)}>
                                        <Palette />
                                        Appearance
                                    </DropdownMenuItem>
                                    <DropdownMenuItem
                                        className={USER_MENU_ROW}
                                        render={<Link href="/settings/sessions" />}
                                    >
                                        <MonitorSmartphone />
                                        Sessions
                                        {onlineCount !== undefined && (
                                            <span className="ml-auto flex items-center gap-1.5 text-xs text-muted-foreground tabular-nums">
                                                <span
                                                    aria-hidden="true"
                                                    className={`size-1.5 rounded-full ${onlineCount > 0 ? 'bg-success-solid' : 'bg-muted-foreground/50'}`}
                                                />
                                                {onlineCount} online
                                            </span>
                                        )}
                                    </DropdownMenuItem>
                                    <DropdownMenuSeparator />
                                    {HELP_LINKS.map(({ label, href, icon: Icon }) => (
                                        <DropdownMenuItem
                                            key={label}
                                            className={cn(USER_MENU_ROW, 'group/link text-muted-foreground')}
                                            render={<a href={href} target="_blank" rel="noopener noreferrer" />}
                                        >
                                            <Icon />
                                            {label}
                                            <ArrowUpRight className="ml-auto size-3.5 opacity-50 group-focus/link:opacity-100" />
                                        </DropdownMenuItem>
                                    ))}
                                    <DropdownMenuSeparator />
                                    <DropdownMenuItem
                                        className={cn(
                                            USER_MENU_ROW,
                                            'focus:bg-danger/10 focus:text-danger focus:[&_svg]:text-danger',
                                        )}
                                        onClick={logout}
                                    >
                                        <LogOut />
                                        Log out
                                    </DropdownMenuItem>
                                </DropdownMenuContent>
                            </DropdownMenu>
                        </div>
                    </div>
                </header>

                <main className="relative flex min-h-0 w-full min-w-0 flex-1 flex-col overflow-x-hidden overflow-y-auto overscroll-contain px-4 pt-4 sm:px-6 sm:pt-6 lg:px-8 lg:pt-8">
                    <div
                        data-slot="app-content"
                        className="mx-auto flex min-h-0 w-full max-w-[1920px] min-w-0 flex-1 flex-col gap-6 after:-mt-6 after:block after:h-4 after:shrink-0 after:content-[''] sm:after:h-6 lg:after:h-8"
                    >
                        <DashboardRealtimeConnected.Provider value={realtimeConnected}>
                            {children}
                        </DashboardRealtimeConnected.Provider>
                    </div>
                </main>
            </div>

            <Sheet open={navOpen} onOpenChange={setNavOpen}>
                <SheetContent
                    side="left"
                    showCloseButton={false}
                    className="w-72 max-w-[85vw] p-0 sm:data-[side=left]:max-w-72 md:hidden"
                >
                    <SheetTitle className="sr-only">Navigation</SheetTitle>
                    {/* Sheets force the popover surface, so the sidebar paints its own. */}
                    <div className="flex min-h-0 flex-1 flex-col bg-sidebar">
                        <RedesignedSidebarPanel
                            currentPath={currentPath}
                            sidebarContext={sidebarContext}
                            onNavigate={() => setNavOpen(false)}
                            version={version}
                            onOpenUpdates={() => update.setOpen(true)}
                        />
                    </div>
                </SheetContent>
            </Sheet>

            {user && <AccountSheet user={user} open={accountOpen} onOpenChange={setAccountOpen} />}
            <AppearanceSheet open={appearanceOpen} onOpenChange={setAppearanceOpen} />
            {version && <UpdateSheet version={version} update={update} />}

            <div
                onContextMenu={(event) => {
                    const toastElement = event.target instanceof Element && event.target.closest('[data-sonner-toast]');
                    if (event.button === 2 && toastElement) {
                        event.preventDefault();
                        dismissToast(toastElement);
                    }
                }}
                onPointerDownCapture={(event) => {
                    if (event.button === 2) event.stopPropagation();
                }}
                onPointerMoveCapture={(event) => {
                    // Keep Sonner's timer pause while preventing a mouse hold from becoming a swipe.
                    const primaryButtonHeld = (event.buttons & 1) !== 0;
                    if (event.pointerType === 'mouse' && primaryButtonHeld) event.stopPropagation();
                }}
            >
                <Toaster
                    position="bottom-right"
                    theme={dark ? 'dark' : 'light'}
                    closeButton
                    gap={8}
                    duration={5000}
                    icons={{
                        success: <CircleCheckIcon className="size-4 shrink-0" />,
                        info: <InfoIcon className="size-4 shrink-0" />,
                        warning: <TriangleAlertIcon className="size-4 shrink-0" />,
                        error: <OctagonXIcon className="size-4 shrink-0" />,
                        loading: <Loader2Icon className="size-4 shrink-0 animate-spin" />,
                    }}
                    toastOptions={{
                        classNames: {
                            toast: 'app-toast',
                            title: 'app-toast-title',
                            description: 'app-toast-description',
                            actionButton: 'app-toast-action',
                            cancelButton: 'app-toast-cancel',
                            closeButton: 'app-toast-close',
                        },
                    }}
                />
            </div>
            <ForceDeleteDialog refused={props.unreachableDelete} />
        </div>
    );
}
