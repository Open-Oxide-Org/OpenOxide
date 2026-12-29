import { Link, router, usePage } from '@inertiajs/react';
import { Bell, CheckCheck } from 'lucide-react';
import { echo, echoIsConfigured } from '@laravel/echo-react';
import { useEffect, useEffectEvent, useState } from 'react';
import { csrfToken } from '../lib/csrfToken';
import { formatWhen } from '../lib/deployment-format';
import { cn } from '../lib/utils';
import { Button } from './ui/button';
import { Popover, PopoverContent, PopoverTrigger } from './ui/popover';

interface InboxItem {
    id: number;
    level: 'success' | 'error' | 'warning';
    title: string;
    body: string;
    url: string | null;
    read_at: string | null;
    created_at: string;
}

interface Inbox {
    unread_count: number;
    results: InboxItem[];
}

const POLL_MS = 15_000;
const EVENT = '.notification.created';
const DOT = { success: 'bg-success-solid', error: 'bg-danger-solid', warning: 'bg-warning-solid' };

function send(url: string, method: 'POST' | 'PATCH') {
    return fetch(url, { method, headers: { Accept: 'application/json', 'X-XSRF-TOKEN': csrfToken() } });
}

/** `live` once new notifications are pushed; until then the count is polled. */
export function NotificationInbox({ live }: { live: boolean }) {
    const page = usePage<{
        unreadNotifications?: number;
        auth?: { user?: { id: number } | null; workspaces?: { active: { id: number } } | null };
    }>().props;
    const shared = page.unreadNotifications ?? 0;
    const userId = page.auth?.user?.id;
    const [open, setOpen] = useState(false);
    const [inbox, setInbox] = useState<Inbox>();
    const [revision, setRevision] = useState(0);
    const unread = inbox?.unread_count ?? shared;

    const onPushed = useEffectEvent((event: { workspace_id: number | null }) => {
        const workspace = page.auth?.workspaces?.active.id;
        if (event.workspace_id == null || event.workspace_id === workspace) setRevision((value) => value + 1);
    });
    useEffect(() => {
        if (userId == null || !echoIsConfigured()) return;
        const channel = echo<'reverb'>().private(`user.${userId}`);
        const listener = (event: { workspace_id: number | null }) => onPushed(event);
        channel.listen(EVENT, listener);
        return () => {
            channel.stopListening(EVENT, listener);
        };
    }, [userId]);

    useEffect(() => {
        const controller = new AbortController();
        const load = () =>
            fetch('/notifications', {
                headers: { Accept: 'application/json' },
                cache: 'no-store',
                signal: controller.signal,
            })
                .then(async (response) => {
                    if (response.ok) setInbox(await response.json());
                })
                // The badge keeps its last count until the next poll.
                .catch(() => {});
        void load();
        const timer = live
            ? undefined
            : window.setInterval(() => {
                  if (!document.hidden) void load();
              }, POLL_MS);
        return () => {
            controller.abort();
            window.clearInterval(timer);
        };
    }, [open, shared, revision, live]);

    const markAll = async () => {
        await send('/notification-reads', 'POST');
        setRevision((value) => value + 1);
    };

    const openItem = async (item: InboxItem) => {
        if (!item.read_at) {
            await send(`/notifications/${item.id}/read`, 'PATCH');
            setRevision((value) => value + 1);
        }
        if (item.url) {
            setOpen(false);
            router.visit(item.url);
        }
    };

    return (
        <Popover open={open} onOpenChange={setOpen}>
            <PopoverTrigger
                aria-label={unread ? `Notifications, ${unread} unread` : 'Notifications'}
                title="Notifications"
                className="relative flex size-8 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors outline-none hover:bg-accent hover:text-foreground aria-expanded:bg-accent aria-expanded:text-foreground focus-visible:ring-2 focus-visible:ring-ring/40"
            >
                <Bell className="size-4" strokeWidth={1.6} />
                {unread > 0 && (
                    <span
                        data-testid="unread-badge"
                        className="absolute top-0 left-[17px] flex h-3.5 min-w-3.5 items-center justify-center rounded-full bg-red-600 px-1 text-[9px] font-semibold text-white tabular-nums ring-2 ring-background"
                    >
                        {unread > 99 ? '99+' : unread}
                    </span>
                )}
            </PopoverTrigger>
            <PopoverContent align="end" className="w-[min(360px,calc(100vw-2rem))] p-0">
                <div className="flex items-center justify-between gap-2 border-b px-3 py-2">
                    <p className="text-[13px] font-semibold">Notifications</p>
                    <Button type="button" variant="ghost" size="sm" disabled={unread === 0} onClick={markAll}>
                        <CheckCheck />
                        Mark all read
                    </Button>
                </div>
                <div className="max-h-[min(420px,60vh)] overflow-y-auto">
                    {!inbox && <p className="px-3 py-6 text-center text-xs text-muted-foreground">Loading…</p>}
                    {inbox?.results.length === 0 && (
                        <p className="px-3 py-6 text-center text-xs text-muted-foreground">
                            Deploy, schedule and backup results appear here.
                        </p>
                    )}
                    <ul className="divide-y">
                        {inbox?.results.map((item) => (
                            <li key={item.id}>
                                <button
                                    type="button"
                                    onClick={() => void openItem(item)}
                                    className={cn(
                                        'flex w-full cursor-pointer items-start gap-2.5 px-3 py-2.5 text-left hover:bg-accent/60',
                                        item.read_at && 'opacity-60',
                                    )}
                                >
                                    <span className={cn('mt-1.5 size-2 shrink-0 rounded-full', DOT[item.level])} />
                                    <span className="min-w-0 flex-1">
                                        <span className="block text-xs font-medium break-words text-foreground">
                                            {item.title}
                                        </span>
                                        <span className="mt-0.5 line-clamp-2 block text-xs break-words text-muted-foreground">
                                            {item.body}
                                        </span>
                                        <span className="mt-0.5 block text-[11px] text-muted-foreground">
                                            {formatWhen(item.created_at)}
                                            {!item.read_at && ' · Unread'}
                                        </span>
                                    </span>
                                </button>
                            </li>
                        ))}
                    </ul>
                </div>
                <Link
                    href="/notification-channels"
                    className="block border-t px-3 py-2 text-center text-xs text-muted-foreground hover:text-foreground"
                    onClick={() => setOpen(false)}
                >
                    Manage delivery channels
                </Link>
            </PopoverContent>
        </Popover>
    );
}
