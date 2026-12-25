import { Check, ChevronRight, Copy, Download, ShieldCheck } from 'lucide-react';
import { type ReactNode, useState } from 'react';
import { copyText } from '../../../lib/clipboard';
import { formatWhen, fullDate } from '../../../lib/deployment-format';
import { revealScrollbar } from '../../../lib/revealScrollbar';
import { cn } from '../../../lib/utils';
import { ServerOptionIcon } from '../../OsLogo';
import { dockerLabel } from '../ServerCard';
import { StateDot } from '../ServerSections';
import type { OverviewServer, OverviewTarget } from './OverviewSection';

export interface OverviewHostDetailsCardProps {
    server: OverviewServer;
    onSelectSection: (section: OverviewTarget) => void;
}

const TRANSPORT: Record<OverviewServer['transport'], string> = {
    auto: 'Auto',
    agent: 'Agent only',
    ssh: 'SSH only',
};

const PROXY: Record<OverviewServer['proxy_status'], { state: string; label: string }> = {
    not_installed: { state: 'idle', label: 'Not installed' },
    running: { state: 'running', label: 'Running' },
    stopped: { state: 'stopped', label: 'Stopped' },
    error: { state: 'failed', label: 'Error' },
};

const SWARM_ROLE: Record<NonNullable<OverviewServer['swarm_role']>, string> = {
    manager: 'Manager',
    worker: 'Worker',
};

const LINKS = [
    { id: 'firewall', label: 'Firewall', hint: 'Rules and ports', Icon: ShieldCheck },
    { id: 'updates', label: 'Updates', hint: 'System packages', Icon: Download },
] as const;

const FOCUS = 'outline-none focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset';

function Group({ title, children }: { title: string; children: ReactNode }) {
    return (
        <div className="py-2 [@media(max-height:850px)]:py-1">
            <h3 className="flex h-6 items-center px-4 text-[11px] font-medium text-muted-foreground/70">{title}</h3>
            <dl>{children}</dl>
        </div>
    );
}

function Row({ label, children }: { label: string; children: ReactNode }) {
    return (
        <div className="flex h-7 min-w-0 items-center gap-3 px-4 text-xs">
            <dt className="shrink-0 text-muted-foreground">{label}</dt>
            <dd className="flex min-w-0 flex-1 items-center justify-end gap-1.5 whitespace-nowrap text-foreground tabular-nums">
                {children}
            </dd>
        </div>
    );
}

function Missing({ children = '—' }: { children?: ReactNode }) {
    return <span className="truncate text-muted-foreground/70">{children}</span>;
}

function Copyable({ label, value }: { label: string; value: string }) {
    const [copied, setCopied] = useState(false);
    const Icon = copied ? Check : Copy;

    const copy = async () => {
        if (!(await copyText(value))) return;
        setCopied(true);
        setTimeout(() => setCopied(false), 1500);
    };

    return (
        <button
            type="button"
            onClick={copy}
            aria-label={`Copy ${label} ${value}`}
            title={copied ? 'Copied' : `Copy ${value}`}
            className={cn(
                'group -mr-1 inline-flex h-6 min-w-0 cursor-pointer items-center gap-1.5 rounded-md px-1 shadow-none! hover:bg-muted/60',
                FOCUS,
            )}
        >
            <Icon aria-hidden="true" className="size-3 shrink-0 text-muted-foreground/60 group-hover:text-foreground" />
            <span className="truncate font-mono">{value}</span>
        </button>
    );
}

export function OverviewHostDetailsCard({ server, onSelectSection }: OverviewHostDetailsCardProps) {
    const offline = server.status === 'offline';
    const proxy = offline ? null : PROXY[server.proxy_status];
    const os = server.os_info?.replace(/\s*\([^)]*\)/, '');
    const docker = dockerLabel(server.docker_version)?.replace(/^Docker /, '');
    const agent = server.agent_version?.split('+')[0];
    const connected = server.agent_status === 'connected';

    return (
        <section aria-label="Host details" className="flex min-w-0 flex-col gap-2 xl:min-h-0">
            <h2 className="flex h-6 shrink-0 items-baseline text-[13px] font-medium text-foreground">Host details</h2>
            <div className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-xl border border-border/70 bg-card">
                <div
                    className="scrollbar-while-scrolling min-h-0 flex-1 divide-y divide-border/50 overflow-y-auto"
                    onScroll={revealScrollbar}
                >
                    <Group title="Runtime & access">
                        <Row label="System">
                            {os ? (
                                <>
                                    <ServerOptionIcon server={server} />
                                    <span className="truncate" title={server.os_info ?? undefined}>
                                        {os}
                                    </span>
                                </>
                            ) : (
                                <Missing>Not detected</Missing>
                            )}
                        </Row>
                        <Row label="Docker">
                            {docker ? (
                                <span className="truncate" title={server.docker_version ?? undefined}>
                                    {docker}
                                </span>
                            ) : (
                                <Missing>Not detected</Missing>
                            )}
                        </Row>
                        <Row label="Public IP">
                            {server.public_ip ? <Copyable label="public IP" value={server.public_ip} /> : <Missing />}
                        </Row>
                        {!server.is_local && (
                            <Row label="SSH">
                                <Copyable
                                    label="SSH address"
                                    value={`${server.username}@${server.host}:${server.port}`}
                                />
                            </Row>
                        )}
                        <Row label="Transport">{TRANSPORT[server.transport]}</Row>
                    </Group>

                    <Group title="Health & platform">
                        <Row label="Agent">
                            {agent ? (
                                <span
                                    className="flex min-w-0 items-center gap-2"
                                    title={`${server.agent_version} · ${server.agent_status}`}
                                >
                                    <StateDot state={connected ? 'running' : 'stopped'} label={agent} />
                                    {connected ? (
                                        <span className="sr-only">connected</span>
                                    ) : (
                                        <span className="truncate text-muted-foreground capitalize">
                                            {server.agent_status}
                                        </span>
                                    )}
                                </span>
                            ) : (
                                <Missing>Not installed</Missing>
                            )}
                        </Row>
                        <Row label="Proxy">
                            {proxy ? <StateDot state={proxy.state} label={proxy.label} /> : <Missing>Unknown</Missing>}
                        </Row>
                        <Row label="Swarm">
                            {server.swarm_role ? (
                                <span className="truncate">
                                    {SWARM_ROLE[server.swarm_role]}
                                    {server.swarm_state && (
                                        <span className="text-muted-foreground"> · {server.swarm_state}</span>
                                    )}
                                </span>
                            ) : (
                                <Missing>Standalone</Missing>
                            )}
                        </Row>
                        <Row label="Checked">
                            {server.last_checked_at ? (
                                <time
                                    dateTime={server.last_checked_at}
                                    title={fullDate(server.last_checked_at)}
                                    className="truncate"
                                >
                                    {formatWhen(server.last_checked_at)}
                                </time>
                            ) : (
                                <Missing>Never</Missing>
                            )}
                        </Row>
                    </Group>
                </div>

                <div className="shrink-0 divide-y divide-border/70 border-t border-border/70">
                    {LINKS.map(({ id, label, hint, Icon }) => (
                        <button
                            key={id}
                            type="button"
                            onClick={() => onSelectSection(id)}
                            className={cn(
                                'group flex h-10 w-full min-w-0 cursor-pointer items-center gap-3 px-4 text-left shadow-none! transition-colors hover:bg-muted/40',
                                FOCUS,
                            )}
                        >
                            <Icon aria-hidden="true" className="size-4 shrink-0 text-muted-foreground" />
                            <span className="text-xs font-medium text-foreground">{label}</span>
                            <span className="min-w-0 flex-1 truncate text-right text-xs text-muted-foreground">
                                {hint}
                            </span>
                            <ChevronRight
                                aria-hidden="true"
                                className="size-3.5 shrink-0 text-muted-foreground/60 group-hover:text-foreground"
                            />
                        </button>
                    ))}
                </div>
            </div>
        </section>
    );
}
