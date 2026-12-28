import { CircleAlert, CircleCheck, Loader2, RefreshCw } from 'lucide-react';
import { type FormEvent, useEffect, useRef, useState } from 'react';
import { cn } from '../../lib/utils';
import { type ApiResult, swarmRequest } from '../services/swarm/api';
import { Disclosure, SHEET_INPUT_CLS, SheetField } from '../shared/SheetFields';
import { ServerOptionIcon } from '../OsLogo';
import { Button } from '../ui/button';
import { SearchSelect } from '../ui/search-select';
import { SheetFooter } from '../ui/sheet';
import { NetworkSheet, SHEET_BODY, SHEET_FORM, type SheetProps } from './NetworkSheet';
import type { AvailableServer, PrivateNetwork } from './types';
import { useNetworkRequest } from './useNetworkRequest';

interface Preflight {
    problems: { code: string; message: string }[];
    suggested_port: number | null;
    installs_tools: boolean;
}

export function AddServerSheet({
    onClose,
    onAdded,
    network,
    servers,
    initialServer,
    ...sheet
}: SheetProps & {
    onAdded: () => void;
    network: PrivateNetwork;
    servers: AvailableServer[];
    initialServer: number | null;
}) {
    const [server, setServer] = useState('');
    const [endpoint, setEndpoint] = useState('');
    const [port, setPort] = useState(String(network.listen_port));
    const [checking, setChecking] = useState(false);
    const [check, setCheck] = useState<ApiResult<Preflight> | null>(null);
    const [errors, setErrors] = useState<Record<string, string>>({});
    const { send, processing } = useNetworkRequest();
    const latest = useRef(0);

    const listenPort = (value: string) => {
        const parsed = Number(value);
        return parsed && parsed !== network.listen_port ? parsed : undefined;
    };

    const inspect = async (id: string, usingPort: string) => {
        const run = ++latest.current;
        setCheck(null);
        setErrors({});
        setChecking(true);
        const result = await swarmRequest<Preflight>('POST', `/networks/${network.id}/preflights`, {
            server_id: Number(id),
            listen_port: listenPort(usingPort),
        });
        // Another server was picked meanwhile.
        if (run !== latest.current) return;
        setChecking(false);
        setCheck(result);
    };

    const choose = (id: string) => {
        setServer(id);
        void inspect(id, port);
    };

    const changePort = (value: string) => {
        latest.current++;
        setChecking(false);
        setPort(value);
        setCheck(null);
    };

    const useSuggested = (suggested: number) => {
        setPort(String(suggested));
        void inspect(server, String(suggested));
    };

    const preselected = useRef(false);
    useEffect(() => {
        // Each check asks the host, so strict mode must not send two.
        if (preselected.current || !servers.some(({ id }) => id === initialServer)) return;
        preselected.current = true;
        choose(String(initialServer));
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, []);

    const submit = (event: FormEvent) => {
        event.preventDefault();
        setErrors({});
        void send('POST', `/networks/${network.id}/peers`, {
            body: {
                kind: 'server',
                server_id: Number(server),
                endpoint_host: endpoint.trim() || undefined,
                listen_port: listenPort(port),
            },
            onDone: () => {
                onAdded();
                onClose();
            },
            onRefused: ({ message, errors: fields }) => setErrors({ ...fields, message }),
        });
    };

    const blocked = check !== null && (!check.ok || check.data.problems.length > 0);
    const fieldError = errors.endpoint_host || errors.listen_port || errors.server_id;

    return (
        <NetworkSheet
            {...sheet}
            onClose={onClose}
            title="Add server"
            description={`Joins ${network.name}. Its public address and SSH stay as they are.`}
        >
            <form onSubmit={submit} className={SHEET_FORM}>
                <div className={SHEET_BODY}>
                    <SheetField
                        label="Server"
                        error={errors.server_id}
                        hint={servers.length === 0 ? 'Every server in this workspace is already on a network.' : null}
                    >
                        <SearchSelect
                            searchable
                            aria-label="Server"
                            placeholder="Choose a server"
                            searchPlaceholder="Search servers…"
                            value={server}
                            onValueChange={choose}
                            disabled={servers.length === 0}
                            options={servers.map(({ id, name }) => ({
                                value: String(id),
                                label: name,
                                icon: <ServerOptionIcon server={{}} />,
                            }))}
                        />
                    </SheetField>

                    {server && (
                        <PreflightResult
                            checking={checking}
                            check={check}
                            onCheck={() => void inspect(server, port)}
                            onUsePort={useSuggested}
                        />
                    )}

                    <Disclosure>
                        <SheetField
                            label="Public endpoint"
                            htmlFor="peer-endpoint"
                            optional
                            error={errors.endpoint_host}
                            hint="Where the others dial this server. Leave empty to use its public address."
                        >
                            <input
                                id="peer-endpoint"
                                value={endpoint}
                                onChange={(event) => setEndpoint(event.target.value)}
                                placeholder="203.0.113.9"
                                autoComplete="off"
                                spellCheck={false}
                                className={cn(SHEET_INPUT_CLS, 'font-mono text-[13px]')}
                            />
                        </SheetField>
                        <SheetField label="UDP port" htmlFor="peer-port" error={errors.listen_port}>
                            <input
                                id="peer-port"
                                type="number"
                                min={1}
                                max={65535}
                                value={port}
                                onChange={(event) => changePort(event.target.value)}
                                className={cn(SHEET_INPUT_CLS, 'font-mono text-[13px]')}
                            />
                        </SheetField>
                    </Disclosure>

                    {errors.message && (
                        <p role="alert" className="text-xs/5 text-danger">
                            {fieldError ?? errors.message}
                        </p>
                    )}
                </div>
                <SheetFooter>
                    <Button type="submit" disabled={!server || checking || processing || blocked}>
                        {processing && <Loader2 className="animate-spin" />}
                        Add server
                    </Button>
                </SheetFooter>
            </form>
        </NetworkSheet>
    );
}

function PreflightResult({
    checking,
    check,
    onCheck,
    onUsePort,
}: {
    checking: boolean;
    check: ApiResult<Preflight> | null;
    onCheck: () => void;
    onUsePort: (port: number) => void;
}) {
    const problems =
        check === null ? [] : check.ok ? check.data.problems.map(({ message }) => message) : [check.message];
    const suggested = check?.ok ? check.data.suggested_port : null;

    return (
        <div aria-live="polite" className="flex items-start gap-3 border-y border-border py-3.5 text-xs/5">
            <div className="flex min-w-0 flex-1 flex-col gap-1.5">
                {checking ? (
                    <Line icon={<Loader2 className="animate-spin text-muted-foreground" />}>Checking the server…</Line>
                ) : check === null ? (
                    <Line icon={<CircleAlert className="text-muted-foreground" />}>
                        Not checked with this port yet.
                    </Line>
                ) : problems.length > 0 ? (
                    problems.map((problem) => (
                        <Line key={problem} icon={<CircleAlert className="text-danger" />}>
                            {problem}
                        </Line>
                    ))
                ) : (
                    <>
                        <Line icon={<CircleCheck className="text-success" />}>Ready to join.</Line>
                        {check.ok && check.data.installs_tools && (
                            <p className="pl-5.5 text-muted-foreground">
                                wireguard-tools is installed first, which can take a minute.
                            </p>
                        )}
                    </>
                )}
                {suggested !== null && !checking && (
                    <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        className="ml-5.5 w-fit"
                        onClick={() => onUsePort(suggested)}
                    >
                        Use port {suggested}
                    </Button>
                )}
            </div>
            <Button
                type="button"
                variant="ghost"
                size="icon-xs"
                aria-label="Check again"
                title="Check again"
                disabled={checking}
                onClick={onCheck}
            >
                <RefreshCw />
            </Button>
        </div>
    );
}

function Line({ icon, children }: { icon: React.ReactNode; children: React.ReactNode }) {
    return (
        <p className="flex items-start gap-2 text-foreground [&>svg]:mt-[3px] [&>svg]:size-3.5 [&>svg]:shrink-0">
            {icon}
            <span className="min-w-0 break-words">{children}</span>
        </p>
    );
}
