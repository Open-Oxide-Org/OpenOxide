import { Check, CheckCircle2, CircleDashed, Copy, Layers, QrCode, Trash2, TriangleAlert } from 'lucide-react';
import { type FormEvent, type ReactNode, useCallback, useEffect, useId, useRef, useState } from 'react';
import { copyText } from '../../lib/clipboard';
import { toIsoDay } from '../../lib/calendarDate';
import { csrfToken } from '../../lib/csrfToken';
import { formatWhen, fullDate } from '../../lib/deployment-format';
import { toast } from '../../lib/toast';
import { cn } from '../../lib/utils';
import { ConfirmDialog, FilterMenu, ListRegion, Toolbar, ToolbarSearch } from '../ListKit';
import { BulkAction, BulkBar, useSelection } from '../servers/show/docker/bulk';
import { McpIssuedToken } from '../settings/McpConnection';
import { Button } from '../ui/button';
import { Checkbox } from '../ui/checkbox';
import { DatePicker } from '../ui/date-picker';
import { Input } from '../ui/input';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../ui/sheet';
import { DataTable, PaginationFooter, TableEmpty, Td, Th, Tr, usePagination } from '../ui/table';
import { Field } from './AccountForms';
import { formatDate } from './formatDate';
import { PairPhone } from './PairPhone';
import { RowsLoading } from './RowsLoading';
import { SCOPES, type TokenScope } from './tokenScopes';

/** MCP tools never read secrets, so only API tokens are offered this one. */
const SECRETS_SCOPE: (typeof SCOPES)[number] = {
    value: 'secrets',
    hint: 'Read secret values',
    warning: 'Exposes environment variables and credentials.',
};

interface ApiToken {
    kind: 'api' | 'mcp';
    expires_at: string | null;
    scopes: TokenScope[] | null;
    id: number;
    name: string;
    prefix: string;
    last_used_at: string | null;
    created_at: string;
}

type UsageFilter = 'all' | 'used' | 'unused';

const USAGE_FILTERS: { value: UsageFilter; label: string; icon: ReactNode }[] = [
    { value: 'all', label: 'All tokens', icon: <Layers className="size-3.5" /> },
    { value: 'used', label: 'Used', icon: <CheckCircle2 className="size-3.5" /> },
    { value: 'unused', label: 'Never used', icon: <CircleDashed className="size-3.5" /> },
];

const endpoint = '/settings/api-tokens';

function headers() {
    return { Accept: 'application/json', 'Content-Type': 'application/json', 'X-XSRF-TOKEN': csrfToken() };
}

function ScopeList({
    options,
    selected,
    onToggle,
}: {
    options: typeof SCOPES;
    selected: TokenScope[];
    onToggle: (scope: TokenScope, checked: boolean) => void;
}) {
    const id = useId();

    return (
        <fieldset className="mt-6">
            <legend className="pb-0.5 text-[13px] leading-5 font-medium text-foreground">Scopes</legend>
            <div className="flex flex-col">
                {options.map(({ value, hint, warning }) => {
                    const required = value === 'read';
                    return (
                        <label
                            key={value}
                            data-testid="scope-row"
                            htmlFor={`${id}-${value}`}
                            className={cn(
                                'flex items-start gap-3 py-2 text-xs leading-5',
                                required ? 'cursor-default' : 'cursor-pointer',
                            )}
                        >
                            <Checkbox
                                id={`${id}-${value}`}
                                className="mt-0.5"
                                disabled={required}
                                checked={selected.includes(value)}
                                onCheckedChange={(checked) => onToggle(value, checked)}
                            />
                            <span className="min-w-0 flex-1">
                                <span className="block font-mono font-medium text-foreground">{value}</span>
                                <span className="block text-muted-foreground">{hint}</span>
                                {warning && (
                                    <span className="flex items-start gap-1.5 text-muted-foreground">
                                        <TriangleAlert
                                            aria-hidden
                                            className={cn(
                                                'mt-1 size-3 shrink-0',
                                                value === 'dangerous' ? 'text-destructive' : 'text-warning',
                                            )}
                                        />
                                        {warning}
                                    </span>
                                )}
                            </span>
                            {required && <span className="shrink-0 text-muted-foreground">Required</span>}
                        </label>
                    );
                })}
            </div>
        </fieldset>
    );
}

export function ApiTokens({
    kind,
    creating,
    onCreateClose,
}: {
    kind: 'api' | 'mcp';
    creating: boolean;
    onCreateClose: () => void;
}) {
    const mcp = kind === 'mcp';
    const label = mcp ? 'MCP' : 'API';
    const [loaded, setTokens] = useState<ApiToken[]>();
    const tokens = loaded?.filter((token) => token.kind === kind);
    const [scopes, setScopes] = useState<TokenScope[]>(['read']);
    const [name, setName] = useState('');
    const [limited, setLimited] = useState(false);
    const [expires, setExpires] = useState('');
    const [issued, setIssued] = useState('');
    const [copied, setCopied] = useState(false);
    const [error, setError] = useState('');
    const [pending, setPending] = useState(false);
    const [revoking, setRevoking] = useState<ApiToken | null>(null);
    const revokingIds = useRef(new Set<number>());
    const [bulkAsking, setBulkAsking] = useState(false);
    const [bulkRunning, setBulkRunning] = useState(false);
    const [pairing, setPairing] = useState(false);
    const [search, setSearch] = useState('');
    const [usage, setUsage] = useState<UsageFilter>('all');
    const nameId = useId();
    const limitId = useId();
    const expiresId = useId();
    const needle = search.trim().toLowerCase();
    const matches = (tokens ?? []).filter(
        (token) =>
            (usage === 'all' || (usage === 'used') === !!token.last_used_at) &&
            `${token.name} ${token.prefix}`.toLowerCase().includes(needle),
    );
    const pagination = usePagination(matches, `${kind}-tokens`);
    const selection = useSelection(matches, pagination.paged, (token) => String(token.id));

    const closeCreate = () => {
        onCreateClose();
        setIssued('');
        setName('');
        setScopes(['read']);
        setLimited(false);
        setExpires('');
        setError('');
    };

    const load = useCallback((signal?: AbortSignal) => {
        fetch(endpoint, { headers: { Accept: 'application/json' }, cache: 'no-store', signal })
            .then(async (response) => {
                if (!response.ok) throw new Error();
                setTokens(await response.json());
            })
            .catch(() => {
                if (!signal?.aborted) setError('Could not load tokens.');
            });
    }, []);
    const reload = useCallback(() => load(), [load]);

    useEffect(() => {
        const controller = new AbortController();
        load(controller.signal);
        return () => controller.abort();
    }, [load]);

    async function create(event: FormEvent) {
        event.preventDefault();
        setPending(true);
        setError('');
        try {
            const response = await fetch(endpoint, {
                method: 'POST',
                headers: headers(),
                body: JSON.stringify({
                    name,
                    kind,
                    scopes: mcp || limited ? scopes : null,
                    // The chosen day counts in full, in the browser's time zone.
                    expires_at: expires ? new Date(`${expires}T23:59:59`).toISOString() : null,
                }),
            });
            const body = await response.json();
            if (!response.ok) {
                setError(body.errors?.name?.[0] ?? body.message ?? 'Could not create the token.');
                return;
            }
            setIssued(body.token);
            setCopied(false);
            setName('');
            setTokens((current) => [body.record, ...(current ?? [])]);
        } catch {
            setError('Could not create the token.');
        } finally {
            setPending(false);
        }
    }

    /** Takes the token off the list once the panel no longer has it; false leaves it there. */
    async function revoke(token: ApiToken) {
        if (revokingIds.current.has(token.id)) return true;
        revokingIds.current.add(token.id);
        try {
            const response = await fetch(`${endpoint}/${token.id}`, { method: 'DELETE', headers: headers() });
            if (!response.ok && response.status !== 404) return false;
        } catch {
            return false;
        } finally {
            revokingIds.current.delete(token.id);
        }
        setTokens((current) => current?.filter((item) => item.id !== token.id));
        return true;
    }

    async function revokeOne(token: ApiToken) {
        setRevoking(null);
        setError('');
        if (!(await revoke(token))) setError('Could not revoke the token.');
    }

    async function revokeSelected() {
        const chosen = selection.picked;
        setBulkAsking(false);
        setBulkRunning(true);
        setError('');
        let revoked = 0;
        for (const token of chosen) {
            if (await revoke(token)) revoked += 1;
        }
        setBulkRunning(false);
        selection.clear();
        const failed = chosen.length - revoked;
        if (failed > 0) toast.error(`${revoked} revoked, ${failed} failed`);
        else toast.success(`${revoked} revoked`);
    }

    return (
        <>
            <Toolbar>
                <div className="flex min-w-0 flex-1 [&>label]:min-w-0">
                    <ToolbarSearch value={search} onChange={setSearch} placeholder="Search tokens" />
                </div>
                <FilterMenu title="Usage" value={usage} options={USAGE_FILTERS} onChange={setUsage} />
                {!mcp && (
                    <Button
                        type="button"
                        variant="outline"
                        className="h-9 gap-1.5"
                        aria-label="Connect phone"
                        title="Connect phone"
                        onClick={() => setPairing(true)}
                    >
                        <QrCode className="size-3.5" />
                        <span className="max-sm:hidden">Connect phone</span>
                    </Button>
                )}
            </Toolbar>
            <ListRegion>
                {error && !creating && (
                    <p role="alert" className="pb-3 text-xs text-destructive">
                        {error}
                    </p>
                )}
                {!tokens && !error && <RowsLoading label={`Loading ${label} tokens`} />}
                {tokens && matches.length === 0 && (
                    <TableEmpty
                        title={tokens.length === 0 ? `No ${label} tokens` : 'No matching tokens'}
                        hint={
                            tokens.length === 0
                                ? mcp
                                    ? 'Create one to connect an AI tool.'
                                    : 'Create one to call the API from scripts and other services.'
                                : 'Try another search or change the filter.'
                        }
                    />
                )}
                {matches.length > 0 && (
                    <DataTable
                        minWidth={1056}
                        footer={
                            <>
                                <BulkBar
                                    count={selection.picked.length}
                                    running={bulkRunning}
                                    onClear={selection.clear}
                                >
                                    <BulkAction
                                        label="Revoke selected"
                                        icon={<Trash2 />}
                                        eligible={selection.picked.length}
                                        running={bulkRunning}
                                        danger
                                        onClick={() => setBulkAsking(true)}
                                    />
                                </BulkBar>
                                <PaginationFooter pagination={pagination} noun="token" />
                            </>
                        }
                        head={
                            <>
                                {selection.head}
                                <Th>Name</Th>
                                <Th width={170}>Token</Th>
                                <Th width={190}>Scopes</Th>
                                <Th width={130}>Expires</Th>
                                <Th width={130}>Created</Th>
                                <Th width={130}>Last used</Th>
                                <Th width={60}>Actions</Th>
                            </>
                        }
                    >
                        {pagination.paged.map((token) => (
                            <Tr key={token.id} selected={selection.picked.includes(token)}>
                                {selection.cell(token, token.name)}
                                <Td height={48}>
                                    <span title={token.name} className="truncate font-medium text-foreground">
                                        {token.name}
                                    </span>
                                </Td>
                                <Td mono muted height={48}>
                                    {token.prefix}…
                                </Td>
                                <Td muted height={48}>
                                    <span title={token.scopes?.join(', ')} className="truncate">
                                        {token.scopes?.join(', ') ?? 'Full access'}
                                    </span>
                                </Td>
                                <Td muted height={48}>
                                    <span title={fullDate(token.expires_at)}>
                                        {!token.expires_at
                                            ? 'Never'
                                            : new Date(token.expires_at) <= new Date()
                                              ? 'Expired'
                                              : formatDate(token.expires_at)}
                                    </span>
                                </Td>
                                <Td muted height={48}>
                                    <span title={fullDate(token.created_at)}>{formatDate(token.created_at)}</span>
                                </Td>
                                <Td muted height={48}>
                                    {token.last_used_at ? (
                                        <CheckCircle2 aria-hidden className="size-3.5 shrink-0" />
                                    ) : (
                                        <CircleDashed aria-hidden className="size-3.5 shrink-0" />
                                    )}
                                    <span title={fullDate(token.last_used_at)}>
                                        {token.last_used_at ? formatWhen(token.last_used_at) : 'Never'}
                                    </span>
                                </Td>
                                <Td height={48}>
                                    <Button
                                        type="button"
                                        variant="ghost"
                                        size="icon"
                                        className="size-7 text-muted-foreground hover:text-destructive"
                                        aria-label={`Revoke token ${token.name}`}
                                        title="Revoke token"
                                        onClick={() => setRevoking(token)}
                                    >
                                        <Trash2 className="size-3.5" />
                                    </Button>
                                </Td>
                            </Tr>
                        ))}
                    </DataTable>
                )}
            </ListRegion>
            <Sheet open={creating} onOpenChange={(open) => !open && closeCreate()}>
                <SheetContent className="p-0 data-[side=right]:max-w-[calc(100%-1.5rem)] sm:data-[side=right]:w-[480px]">
                    <SheetHeader className="px-4 py-5 pr-14 sm:px-6 sm:pr-14">
                        <SheetTitle>New {label} token</SheetTitle>
                        <SheetDescription className="text-xs">
                            {mcp ? (
                                'An AI tool using this token works only in the current workspace.'
                            ) : (
                                <>
                                    Send as{' '}
                                    <code className="font-mono text-foreground">
                                        Authorization: Bearer &lt;token&gt;
                                    </code>{' '}
                                    to <code className="font-mono text-foreground">/api/v1</code>. A token without
                                    limited scopes has full API access, including existing unscoped tokens.
                                </>
                            )}
                        </SheetDescription>
                    </SheetHeader>
                    {issued ? (
                        <div className="min-h-0 flex-1 overflow-y-auto px-4 py-5 sm:px-6">
                            {mcp ? (
                                <McpIssuedToken token={issued} />
                            ) : (
                                <div className="rounded-lg border border-warning-border bg-warning-bg p-3">
                                    <div className="flex items-center justify-between gap-2">
                                        <p role="status" className="text-xs font-medium text-warning">
                                            Copy this token now. You won’t see it again.
                                        </p>
                                    </div>
                                    <div className="mt-2 flex items-center gap-1 rounded-md border bg-card py-1 pr-1 pl-3">
                                        <code
                                            data-testid="issued-token"
                                            className="min-w-0 flex-1 py-1 font-mono text-xs leading-5 break-all text-foreground"
                                        >
                                            {issued}
                                        </code>
                                        <Button
                                            type="button"
                                            variant="ghost"
                                            size="icon"
                                            className="size-8"
                                            aria-label={copied ? 'Token copied' : 'Copy token'}
                                            title={copied ? 'Copied' : 'Copy token'}
                                            onClick={async () => setCopied(await copyText(issued))}
                                        >
                                            {copied ? <Check className="text-success" /> : <Copy />}
                                        </Button>
                                    </div>
                                </div>
                            )}
                        </div>
                    ) : (
                        <form onSubmit={create} className="flex min-h-0 flex-1 flex-col">
                            <div className="min-h-0 flex-1 overflow-y-auto px-4 py-5 sm:px-6">
                                <Field
                                    label="Name"
                                    htmlFor={nameId}
                                    hint={mcp ? 'Name it after the tool that will use it.' : undefined}
                                    error={error}
                                >
                                    <Input
                                        id={nameId}
                                        placeholder={mcp ? 'e.g. Claude Code' : 'e.g. CI'}
                                        required
                                        autoFocus
                                        maxLength={80}
                                        value={name}
                                        onChange={(e) => setName(e.target.value)}
                                    />
                                </Field>
                                <div className="mt-6">
                                    <Field label="Expires" htmlFor={expiresId}>
                                        <DatePicker
                                            id={expiresId}
                                            min={toIsoDay(new Date())}
                                            value={expires}
                                            onValueChange={setExpires}
                                            placeholder="Never expires"
                                        />
                                    </Field>
                                </div>
                                {!mcp && (
                                    <label
                                        htmlFor={limitId}
                                        className="mt-6 flex cursor-pointer items-start gap-3 text-xs leading-5"
                                    >
                                        <Checkbox
                                            id={limitId}
                                            className="mt-0.5"
                                            checked={limited}
                                            onCheckedChange={(checked) => setLimited(checked)}
                                        />
                                        <span className="min-w-0 flex-1">
                                            <span className="block font-medium text-foreground">Limit scopes</span>
                                            <span className="block text-muted-foreground">
                                                Unchecked, the token has full API access.
                                            </span>
                                        </span>
                                    </label>
                                )}
                                {(mcp || limited) && (
                                    <ScopeList
                                        options={mcp ? SCOPES : [...SCOPES, SECRETS_SCOPE]}
                                        selected={scopes}
                                        onToggle={(scope, checked) =>
                                            setScopes((current) =>
                                                checked
                                                    ? [...current, scope]
                                                    : current.filter((value) => value !== scope),
                                            )
                                        }
                                    />
                                )}
                            </div>
                            <SheetFooter className="px-4 py-3 sm:px-6">
                                <Button type="submit" size="sm" disabled={pending || !name.trim()}>
                                    {pending ? 'Creating…' : 'Create token'}
                                </Button>
                            </SheetFooter>
                        </form>
                    )}
                </SheetContent>
            </Sheet>
            <Sheet open={pairing} onOpenChange={(open) => !open && setPairing(false)}>
                <SheetContent className="p-0 data-[side=right]:max-w-[calc(100%-1.5rem)] sm:data-[side=right]:w-[480px]">
                    <SheetHeader className="px-4 py-5 pr-14 sm:px-6 sm:pr-14">
                        <SheetTitle>Connect phone</SheetTitle>
                        <SheetDescription className="text-xs">
                            Sign in the mobile app by scanning a code.
                        </SheetDescription>
                    </SheetHeader>
                    <div className="min-h-0 flex-1 overflow-y-auto px-4 py-5 sm:px-6">
                        <PairPhone onConnected={reload} onDone={() => setPairing(false)} />
                    </div>
                </SheetContent>
            </Sheet>
            <ConfirmDialog
                open={bulkAsking}
                onClose={() => setBulkAsking(false)}
                onConfirm={() => void revokeSelected()}
                title={`Revoke ${selection.picked.length} ${selection.picked.length === 1 ? 'token' : 'tokens'}?`}
                description="Clients using them stop working immediately."
                confirmLabel="Revoke"
            />
            <ConfirmDialog
                open={!!revoking}
                onClose={() => setRevoking(null)}
                onConfirm={() => revoking && void revokeOne(revoking)}
                title={`Revoke "${revoking?.name}"?`}
                description="Clients using this token stop working immediately."
                confirmLabel="Revoke"
            />
        </>
    );
}
