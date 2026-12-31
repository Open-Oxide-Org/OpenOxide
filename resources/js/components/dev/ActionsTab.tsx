import {
    Activity,
    ArrowLeftRight,
    Eraser,
    ListPlus,
    LoaderCircle,
    type LucideIcon,
    Play,
    Radio,
    Send,
    Trash2,
} from 'lucide-react';
import { type ReactNode, useState } from 'react';
import { Button } from '../ui/button';
import { DotLabel } from '../ui/dot-label';
import { SearchSelect } from '../ui/search-select';
import { CellIcon } from '../ui/table';
import { type AgentServer, useAgentServers } from './AgentsTab';
import { api, failureText } from './api';
import { Code } from './Code';
import { serverDetail, ServerIcons, ServerLabel } from './ServerLabel';
import { Empty, Section } from './SpanTable';

type Probe = 'ping' | 'ssh' | 'queued' | 'broadcast' | 'test_job';

interface Outcome {
    ok: boolean;
    message?: string;
    report?: { ms: number; transport: string; path: string | null; rttMs: number | null };
}

const SERVER_PROBES = [
    {
        probe: 'ping',
        label: 'Ping over its transport',
        about: 'A read-only call the way the panel normally reaches it.',
        icon: Activity,
    },
    {
        probe: 'ssh',
        label: 'Same call over SSH',
        about: 'Skips the agent, to compare the two.',
        icon: ArrowLeftRight,
    },
    {
        probe: 'queued',
        label: 'Same call from a queued job',
        about: 'Made by a queue worker; the result shows in Traces.',
        icon: ListPlus,
    },
] as const;

const PANEL_PROBES = [
    {
        probe: 'broadcast',
        label: 'Broadcast a test event',
        about: 'Sent on your own private channel; see Pub/Sub.',
        icon: Radio,
    },
    {
        probe: 'test_job',
        label: 'Queue a test job',
        about: 'A job that does nothing; see Queues.',
        icon: Send,
    },
] as const;

const serverOption = (server: AgentServer) => ({
    value: String(server.id),
    label: server.name,
    detail: serverDetail(server),
    icon: <ServerIcons server={server} />,
});

const describe = (outcome: Outcome) => {
    const report = outcome.report;
    if (!report) return outcome.message ?? (outcome.ok ? 'Done.' : 'Failed.');
    const path = report.path ? ` · ${report.path} ${report.rttMs} ms RTT` : '';
    return `${report.ms} ms over ${report.transport}${path}`;
};

export function ActionsTab({ onClear }: { onClear: () => void }) {
    const servers = useAgentServers(5000);
    const [chosen, setChosen] = useState('');
    const [busy, setBusy] = useState<Probe | null>(null);
    const [log, setLog] = useState<
        { id: number; label: string; ok: boolean; text: string; serverId?: number; report?: Outcome['report'] }[]
    >([]);
    const server = chosen || String(servers[0]?.id ?? '');

    const run = async (probe: Probe, label: string, serverId?: number) => {
        setBusy(probe);
        let ok = false;
        let text: string;
        let report: Outcome['report'];
        try {
            const outcome = await api<Outcome>('/dev/inspector/probes', {
                method: 'POST',
                body: JSON.stringify({ probe, server_id: serverId }),
            });
            ok = outcome.ok;
            text = describe(outcome);
            report = outcome.report;
        } catch (failure) {
            text = failureText(failure);
        }
        setLog((current) => [{ id: Date.now(), label, ok, text, serverId, report }, ...current].slice(0, 30));
        setBusy(null);
    };

    return (
        <div className="flex shrink-0 flex-col gap-6">
            <div className="grid grid-cols-1 gap-4 xl:grid-cols-2">
                <Card
                    title="Server"
                    action={
                        <SearchSelect
                            variant="toolbar"
                            aria-label="Server"
                            placeholder="No servers"
                            searchable
                            value={server}
                            options={servers.map(serverOption)}
                            triggerDetail
                            onValueChange={setChosen}
                            className="min-w-0 shrink"
                        />
                    }
                >
                    {SERVER_PROBES.map(({ probe, label, about, icon }) => (
                        <ActionRow
                            key={probe}
                            icon={icon}
                            label={label}
                            about={about}
                            running={busy === probe}
                            disabled={busy !== null || !server}
                            onRun={() => void run(probe, label, Number(server))}
                        />
                    ))}
                </Card>
                <Card title="Panel">
                    {PANEL_PROBES.map(({ probe, label, about, icon }) => (
                        <ActionRow
                            key={probe}
                            icon={icon}
                            label={label}
                            about={about}
                            running={busy === probe}
                            disabled={busy !== null}
                            onRun={() => void run(probe, label)}
                        />
                    ))}
                    <ActionRow
                        icon={Eraser}
                        runIcon={Trash2}
                        label="Clear the inspector's buffer"
                        about="Forgets every trace held in memory."
                        onRun={onClear}
                    />
                </Card>
            </div>
            <Section title="Results" count={log.length}>
                {log.length === 0 ? (
                    <Empty
                        title="No probes run yet"
                        hint="Every probe is fixed and read-only. iroh picks Direct or Relay itself."
                    />
                ) : (
                    <ul className="divide-y divide-border/60 rounded-xl border border-border/70 bg-card/40">
                        {log.map((entry) => (
                            <li
                                key={entry.id}
                                className="grid gap-x-4 gap-y-1 px-4 py-2.5 text-[13px]/5 md:grid-cols-[13rem_minmax(0,14rem)_minmax(0,1fr)]"
                            >
                                <DotLabel tone={entry.ok ? 'success' : 'danger'} className="font-medium">
                                    {entry.label}
                                </DotLabel>
                                <span className="min-w-0">
                                    {entry.serverId === undefined ? (
                                        <span className="text-muted-foreground">Panel</span>
                                    ) : (
                                        <ServerLabel servers={servers} id={entry.serverId} />
                                    )}
                                </span>
                                <span className="flex min-w-0 flex-col gap-1 [overflow-wrap:anywhere] text-muted-foreground">
                                    {entry.text}
                                    {entry.report && (
                                        <Code
                                            language="json"
                                            code={JSON.stringify(entry.report)}
                                            className="text-xs text-foreground"
                                        />
                                    )}
                                </span>
                            </li>
                        ))}
                    </ul>
                )}
            </Section>
        </div>
    );
}

function Card({ title, action, children }: { title: string; action?: ReactNode; children: ReactNode }) {
    return (
        <section className="min-w-0 rounded-xl border border-border/70 bg-card/40">
            <div className="flex h-13 items-center justify-between gap-4 border-b border-border/60 px-4">
                <h3 className="text-sm font-semibold text-foreground">{title}</h3>
                {action}
            </div>
            <ul className="divide-y divide-border/60">{children}</ul>
        </section>
    );
}

function ActionRow({
    icon: Icon,
    runIcon: RunIcon = Play,
    label,
    about,
    running = false,
    disabled,
    onRun,
}: {
    icon: LucideIcon;
    runIcon?: LucideIcon;
    label: string;
    about: string;
    running?: boolean;
    disabled?: boolean;
    onRun: () => void;
}) {
    return (
        <li className="flex items-center gap-3 px-4 py-3">
            <CellIcon>
                <Icon className="size-4" />
            </CellIcon>
            <div className="min-w-0 flex-1">
                <p className="text-[13px]/5 font-medium text-foreground">{label}</p>
                <p className="text-xs text-muted-foreground">{about}</p>
            </div>
            <Button
                variant="outline"
                size="icon"
                className="size-8"
                aria-label={label}
                title={RunIcon === Play ? 'Run' : 'Clear'}
                disabled={disabled}
                onClick={onRun}
            >
                {running ? <LoaderCircle className="animate-spin" /> : <RunIcon />}
            </Button>
        </li>
    );
}
