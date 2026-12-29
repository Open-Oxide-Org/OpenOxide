import {
    AppWindow,
    Clock,
    Cpu,
    Globe,
    Laptop,
    Layers,
    LogOut,
    Monitor,
    MonitorSmartphone,
    Smartphone,
    X,
} from 'lucide-react';
import { useEffect, useState, type ReactNode } from 'react';
import { csrfToken } from '../../lib/csrfToken';
import { formatWhen, fullDate } from '../../lib/deployment-format';
import { ConfirmDialog, ListRegion, SearchInput, SectionHeader, Toolbar, ToolbarButton } from '../ListKit';
import { cn } from '../../lib/utils';
import { Button } from '../ui/button';
import { Checkbox } from '../ui/checkbox';
import { SearchSelect, type SearchSelectOption } from '../ui/search-select';
import { DataTable, PaginationFooter, TableEmpty, Td, Th, Tr, usePagination } from '../ui/table';
import { RowsLoading } from './RowsLoading';

interface ActiveSession {
    key: string;
    ip_address: string | null;
    browser: string;
    os: string;
    last_activity: string;
    is_current: boolean;
}

const endpoint = '/settings/active-sessions';

type DeviceFilter = 'all' | 'current' | 'others' | `${'type' | 'browser' | 'os'}:${string}`;
type ActivityFilter = 'any' | 'day' | 'week' | 'month' | 'older';
type Sort = { by: 'ip' | 'activity'; direction: 'asc' | 'desc' };

const DAY = 24 * 60 * 60 * 1000;
const NEWEST_FIRST: Sort = { by: 'activity', direction: 'desc' };

const ACTIVITY_OPTIONS: { value: ActivityFilter; label: string }[] = [
    { value: 'any', label: 'Any time' },
    { value: 'day', label: 'Last 24 hours' },
    { value: 'week', label: 'Last 7 days' },
    { value: 'month', label: 'Last 30 days' },
    { value: 'older', label: 'Older than 30 days' },
];

const deviceType = (session: ActiveSession) => (['iOS', 'Android'].includes(session.os) ? 'Mobile' : 'Desktop');

function matchesDevice(session: ActiveSession, filter: DeviceFilter) {
    if (filter === 'all') return true;
    if (filter === 'current' || filter === 'others') return session.is_current === (filter === 'current');
    return [`type:${deviceType(session)}`, `browser:${session.browser}`, `os:${session.os}`].includes(filter);
}

function matchesActivity(session: ActiveSession, filter: ActivityFilter) {
    const age = Date.now() - Date.parse(session.last_activity);
    switch (filter) {
        case 'any':
            return true;
        case 'day':
            return age <= DAY;
        case 'week':
            return age <= 7 * DAY;
        case 'month':
            return age <= 30 * DAY;
        case 'older':
            return age > 30 * DAY;
    }
}

/** Scopes, then the device types, browsers and systems found in `sessions`, counted over `counted`. */
function deviceOptions(sessions: ActiveSession[], counted: ActiveSession[], selected: DeviceFilter) {
    const facet = (
        prefix: 'type' | 'browser' | 'os',
        read: (session: ActiveSession) => string,
        icon: (name: string) => ReactNode,
    ) =>
        [...new Set(sessions.map(read))]
            .toSorted((a, b) => a.localeCompare(b))
            .map((name) => ({ value: `${prefix}:${name}` as const, label: name, icon: icon(name) }));

    const scopes: { value: DeviceFilter; label: string; icon: ReactNode }[] = [
        { value: 'all', label: 'All', icon: <Layers className="size-3.5" /> },
        { value: 'current', label: 'This device', icon: <Monitor className="size-3.5" /> },
        { value: 'others', label: 'Other devices', icon: <MonitorSmartphone className="size-3.5" /> },
    ];
    const found = [
        ...facet('type', deviceType, (name) =>
            name === 'Mobile' ? <Smartphone className="size-3.5" /> : <Laptop className="size-3.5" />,
        ),
        ...facet(
            'browser',
            (session) => session.browser,
            () => <AppWindow className="size-3.5" />,
        ),
        ...facet(
            'os',
            (session) => session.os,
            () => <Cpu className="size-3.5" />,
        ),
    ];
    // A revoked session can take the selected facet with it; keep its label on the trigger.
    if (selected.includes(':') && !found.some((option) => option.value === selected)) {
        found.push({
            value: selected as `os:${string}`,
            label: selected.slice(selected.indexOf(':') + 1),
            icon: <Monitor className="size-3.5" />,
        });
    }

    const count = (value: DeviceFilter) => counted.filter((session) => matchesDevice(session, value)).length;
    return [
        ...scopes.map((option) => withCount(option, count(option.value))),
        ...found
            .map((option) => ({ ...option, count: count(option.value) }))
            .filter((option) => option.count > 0 || option.value === selected)
            .map(({ count, ...option }) => withCount(option, count)),
    ];
}

const withCount = (option: SearchSelectOption, count: number): SearchSelectOption => ({
    ...option,
    detail: String(count),
    inlineDetail: true,
});

function compareSessions(a: ActiveSession, b: ActiveSession, { by, direction }: Sort) {
    const ascending =
        by === 'ip'
            ? (a.ip_address ?? '').localeCompare(b.ip_address ?? '', undefined, { numeric: true })
            : Date.parse(a.last_activity) - Date.parse(b.last_activity);
    return direction === 'asc' ? ascending : -ascending;
}

const deviceLabel = (session: ActiveSession) => `${session.browser} on ${session.os}`;

export function ActiveSessions() {
    const [sessions, setSessions] = useState<ActiveSession[] | null>();
    const [error, setError] = useState('');
    const [pending, setPending] = useState(false);
    const [confirming, setConfirming] = useState<'others' | 'selected' | null>(null);
    const [checked, setChecked] = useState<string[]>([]);
    const [search, setSearch] = useState('');
    const [device, setDevice] = useState<DeviceFilter>('all');
    const [activity, setActivity] = useState<ActivityFilter>('any');
    const [sort, setSort] = useState<Sort>(NEWEST_FIRST);
    const [revision, setRevision] = useState(0);
    const refresh = () => setRevision((value) => value + 1);

    useEffect(() => {
        const controller = new AbortController();

        async function load() {
            try {
                const response = await fetch(endpoint, {
                    headers: { Accept: 'application/json' },
                    cache: 'no-store',
                    signal: controller.signal,
                });
                if (!response.ok) throw new Error();
                const data: ActiveSession[] | null = await response.json();
                if (!controller.signal.aborted) setSessions(data);
            } catch {
                if (!controller.signal.aborted) setError('Could not load active sessions.');
            }
        }

        void load();
        return () => controller.abort();
    }, [revision]);

    useEffect(() => {
        const invalidate = () => setRevision((value) => value + 1);
        window.addEventListener('dashboard:settings-invalidated', invalidate);
        window.addEventListener('focus', invalidate);
        return () => {
            window.removeEventListener('dashboard:settings-invalidated', invalidate);
            window.removeEventListener('focus', invalidate);
        };
    }, []);

    async function signOut(key?: string) {
        const response = await fetch(key ? `${endpoint}/${encodeURIComponent(key)}` : endpoint, {
            method: 'DELETE',
            headers: {
                Accept: 'application/json',
                'X-XSRF-TOKEN': csrfToken(),
            },
        });
        if (!response.ok && !(key && response.status === 404)) throw new Error();
    }

    async function revoke(key?: string) {
        setPending(true);
        setError('');

        try {
            await signOut(key);
            refresh();
        } catch {
            setError('Could not sign out the selected devices.');
        } finally {
            setPending(false);
        }
    }

    async function revokeSelected(keys: string[]) {
        setPending(true);
        setError('');

        const failed: string[] = [];
        for (const key of keys) {
            try {
                await signOut(key);
            } catch {
                failed.push(key);
            }
        }
        // Failed sessions stay checked so they can be retried.
        setChecked(failed);
        if (failed.length > 0) setError(`Could not sign out ${failed.length} of ${keys.length} sessions.`);
        setPending(false);
        refresh();
    }

    const newestFirst = sort.by === 'activity' && sort.direction === 'desc';
    const needle = search.trim().toLowerCase();
    const found = (sessions ?? []).filter((session) =>
        `${deviceLabel(session)} ${session.ip_address ?? ''}`.toLowerCase().includes(needle),
    );
    const inActivity = found.filter((session) => matchesActivity(session, activity));
    const onDevice = found.filter((session) => matchesDevice(session, device));
    const matches = inActivity
        .filter((session) => matchesDevice(session, device))
        .toSorted(
            (a, b) => (newestFirst ? Number(b.is_current) - Number(a.is_current) : 0) || compareSessions(a, b, sort),
        );
    const filtered = needle !== '' || device !== 'all' || activity !== 'any';
    const pagination = usePagination(matches, 'account-sessions');
    const { page, pageSize } = pagination;
    const selectable = pagination.paged.filter((session) => !session.is_current).map((session) => session.key);
    const selected = selectable.filter((key) => checked.includes(key));
    const allSelected = selectable.length > 0 && selected.length === selectable.length;

    useEffect(() => setChecked([]), [search, device, activity, sort, page, pageSize]);

    function toggleSort(by: Sort['by']) {
        const first = by === 'ip' ? 'asc' : 'desc';
        const flipped = sort.direction === 'asc' ? 'desc' : 'asc';
        setSort({ by, direction: sort.by === by ? flipped : first });
        pagination.setPage(1);
    }

    function clearFilters() {
        setSearch('');
        setDevice('all');
        setActivity('any');
        pagination.setPage(1);
    }

    return (
        <>
            <SectionHeader
                title="Sessions"
                description="Devices currently signed in to your account."
                action={
                    selected.length === 0 &&
                    sessions?.some((session) => !session.is_current) && (
                        <Button
                            type="button"
                            variant="destructive"
                            className="h-9 gap-1.5"
                            disabled={pending}
                            onClick={() => setConfirming('others')}
                        >
                            <LogOut className="size-3.5" />
                            Sign out others
                        </Button>
                    )
                }
            />
            {sessions !== null && (
                <Toolbar
                    action={
                        selected.length > 0 && (
                            <div className="flex shrink-0 items-center gap-1">
                                <Button
                                    type="button"
                                    variant="destructive"
                                    size="sm"
                                    disabled={pending}
                                    aria-label={`Sign out selected (${selected.length})`}
                                    onClick={() => setConfirming('selected')}
                                >
                                    <span>
                                        Sign out<span className="max-sm:hidden"> selected</span> ({selected.length})
                                    </span>
                                </Button>
                                <Button
                                    type="button"
                                    variant="ghost"
                                    size="icon"
                                    className="size-7 text-muted-foreground"
                                    disabled={pending}
                                    aria-label="Clear selection"
                                    title="Clear selection"
                                    onClick={() => setChecked([])}
                                >
                                    <X className="size-3.5" />
                                </Button>
                            </div>
                        )
                    }
                >
                    <SearchInput
                        className="min-w-0 flex-[1_1_160px]"
                        value={search}
                        onChange={(e) => {
                            setSearch(e.target.value);
                            pagination.setPage(1);
                        }}
                        placeholder="Search device or IP…"
                        aria-label="Search device or IP"
                    />
                    <SearchSelect
                        variant="toolbar"
                        aria-label="Device"
                        searchPlaceholder="Search devices…"
                        className="max-sm:[&>span:nth-child(2)]:max-w-18"
                        active={device !== 'all'}
                        value={device}
                        options={deviceOptions(sessions ?? [], inActivity, device)}
                        onValueChange={(value) => {
                            setDevice(value as DeviceFilter);
                            pagination.setPage(1);
                        }}
                    />
                    <SearchSelect
                        variant="toolbar"
                        aria-label="Last active"
                        className={cn(
                            'max-sm:[&>span:nth-child(2)]:hidden',
                            activity !== 'any' && 'max-sm:border-foreground/30 max-sm:[&>span]:text-foreground',
                        )}
                        triggerIcon={<Clock className="size-3.5" />}
                        active={activity !== 'any'}
                        value={activity}
                        options={ACTIVITY_OPTIONS.map((option) =>
                            withCount(
                                option,
                                onDevice.filter((session) => matchesActivity(session, option.value)).length,
                            ),
                        )}
                        onValueChange={(value) => {
                            setActivity(value as ActivityFilter);
                            pagination.setPage(1);
                        }}
                    />
                    {filtered && (
                        <ToolbarButton
                            icon={X}
                            className="w-8 justify-center px-0"
                            aria-label="Clear filters"
                            title="Clear filters"
                            onClick={clearFilters}
                        />
                    )}
                </Toolbar>
            )}
            <ListRegion>
                {error && (
                    <p role="alert" className="pb-3 text-xs text-destructive">
                        {error}{' '}
                        <button
                            type="button"
                            className="cursor-pointer underline underline-offset-2"
                            onClick={() => {
                                setError('');
                                refresh();
                            }}
                        >
                            Refresh
                        </button>
                    </p>
                )}
                {sessions === null && (
                    <TableEmpty title="Sessions are not tracked" hint="Available with database-backed sessions." />
                )}
                {sessions === undefined && !error && <RowsLoading label="Loading sessions" />}
                {sessions && matches.length === 0 && (
                    <TableEmpty
                        className="py-10"
                        icon={<Monitor className="size-6" />}
                        title={sessions.length === 0 ? 'No active sessions' : 'No matching sessions'}
                        hint={sessions.length === 0 ? undefined : 'Try another search or clear the filters.'}
                    />
                )}
                {matches.length > 0 && (
                    <DataTable
                        minWidth={620}
                        footer={<PaginationFooter pagination={pagination} noun="session" />}
                        head={
                            <>
                                <Th
                                    width={48}
                                    className="px-0! [&>[role=separator]]:hidden [&>span]:justify-center [&>span]:overflow-visible"
                                >
                                    <Checkbox
                                        aria-label="Select all sessions on this page"
                                        checked={allSelected}
                                        indeterminate={selected.length > 0 && !allSelected}
                                        disabled={pending || selectable.length === 0}
                                        onCheckedChange={(on) => setChecked(on ? selectable : [])}
                                    />
                                </Th>
                                <Th icon={<Monitor className="size-3.5" />}>Device</Th>
                                <Th width={120}>Status</Th>
                                <Th
                                    width={150}
                                    className="max-sm:w-34!"
                                    icon={<Globe className="size-3.5" />}
                                    sorted={sort.by === 'ip' ? sort.direction : undefined}
                                    onSort={() => toggleSort('ip')}
                                >
                                    IP
                                </Th>
                                <Th
                                    width={120}
                                    className="max-sm:w-22!"
                                    icon={<Clock className="size-3.5" />}
                                    sorted={sort.by === 'activity' ? sort.direction : undefined}
                                    onSort={() => toggleSort('activity')}
                                >
                                    Active
                                </Th>
                                <Th width={60}>Actions</Th>
                            </>
                        }
                    >
                        {pagination.paged.map((session) => {
                            const label = deviceLabel(session);
                            const DeviceIcon = deviceType(session) === 'Mobile' ? Smartphone : Monitor;
                            const ip = session.ip_address ?? 'Unknown IP';
                            return (
                                <Tr key={session.key} selected={selected.includes(session.key)}>
                                    <Td height={48} className="justify-center px-0!">
                                        <Checkbox
                                            aria-label={session.is_current ? 'This device' : `Select ${label}, ${ip}`}
                                            checked={selected.includes(session.key)}
                                            disabled={pending || session.is_current}
                                            onCheckedChange={(on) =>
                                                setChecked(
                                                    on
                                                        ? [...selected, session.key]
                                                        : selected.filter((key) => key !== session.key),
                                                )
                                            }
                                        />
                                    </Td>
                                    <Td height={48}>
                                        <DeviceIcon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
                                        <span title={label} className="truncate font-medium text-foreground">
                                            {label}
                                        </span>
                                    </Td>
                                    <Td muted height={48}>
                                        {session.is_current ? (
                                            <Monitor aria-hidden className="size-3.5 shrink-0" />
                                        ) : (
                                            <MonitorSmartphone aria-hidden className="size-3.5 shrink-0" />
                                        )}
                                        <span className="truncate">
                                            {session.is_current ? 'This device' : 'Signed in'}
                                        </span>
                                    </Td>
                                    <Td mono muted height={48}>
                                        <span title={ip} className="truncate">
                                            {ip}
                                        </span>
                                    </Td>
                                    <Td muted height={48}>
                                        <time
                                            dateTime={session.last_activity}
                                            title={fullDate(session.last_activity)}
                                            className="truncate"
                                        >
                                            {formatWhen(session.last_activity)}
                                        </time>
                                    </Td>
                                    <Td height={48}>
                                        {!session.is_current && (
                                            <Button
                                                type="button"
                                                variant="ghost"
                                                size="icon"
                                                className="size-7 shrink-0 text-muted-foreground hover:text-destructive"
                                                disabled={pending}
                                                aria-label={`Sign out ${label}`}
                                                title="Sign out"
                                                onClick={() => void revoke(session.key)}
                                            >
                                                <LogOut className="size-3.5" />
                                            </Button>
                                        )}
                                    </Td>
                                </Tr>
                            );
                        })}
                    </DataTable>
                )}
                <ConfirmDialog
                    open={confirming !== null}
                    onClose={() => setConfirming(null)}
                    onConfirm={() => {
                        setConfirming(null);
                        void (confirming === 'selected' ? revokeSelected(selected) : revoke());
                    }}
                    title={
                        confirming === 'selected'
                            ? `Sign out ${selected.length} selected ${selected.length === 1 ? 'session' : 'sessions'}?`
                            : 'Sign out other devices?'
                    }
                    description={
                        confirming === 'selected'
                            ? 'The selected sessions end immediately. This device stays signed in.'
                            : 'Every session except this one ends immediately.'
                    }
                    confirmLabel="Sign out"
                />
            </ListRegion>
        </>
    );
}
