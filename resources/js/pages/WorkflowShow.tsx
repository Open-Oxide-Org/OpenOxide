import { Head, router } from '@inertiajs/react';
import {
    Ban,
    Check,
    Copy,
    Download,
    FlaskConical,
    History,
    Pause,
    Play,
    Power,
    RefreshCw,
    Workflow as WorkflowIcon,
} from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { ConfirmDialog, SectionHeader } from '../components/ListKit';
import { Button } from '../components/ui/button';
import { SAMPLE_GRAPH } from '../components/workflows/sample';
import { WorkflowEditor } from '../components/workflows/WorkflowEditor';
import { cancelRun, WorkflowRuns } from '../components/workflows/WorkflowRuns';
import {
    isRunActive,
    NODE_META,
    type PickerOption,
    type StepStatus,
    TRIGGER_META,
    type Workflow,
    type WorkflowGraph,
    type WorkflowRun,
    type WorkflowTrigger,
    webhookUrl,
} from '../components/workflows/types';
import { useWorkflowRuns } from '../hooks/useWorkflowRuns';
import { describeCron } from '../lib/cron';
import { toast } from '../lib/toast';
import { setPageContext } from '../lib/pageContextNav';

type Tab = 'editor' | 'runs';

function IconAction({
    label,
    active,
    className,
    children,
    ...props
}: { label: string; active?: boolean; className?: string } & Omit<
    React.ComponentProps<typeof Button>,
    'size' | 'variant'
>) {
    return (
        <Button
            variant="ghost"
            size="icon-sm"
            aria-label={label}
            title={label}
            className={`size-8 text-muted-foreground hover:text-foreground ${active ? 'bg-muted text-foreground' : ''} ${className ?? ''}`}
            {...props}
        >
            {children}
        </Button>
    );
}

const sameJson = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

function triggerSummary(trigger: WorkflowTrigger): string {
    switch (trigger.kind) {
        case 'schedule':
            return describeCron(trigger.cron, trigger.timezone ?? 'UTC') ?? trigger.cron;
        case 'webhook':
            return 'Runs when its webhook is called';
        case 'manual':
            return 'Runs when you start it';
        default:
            return `Runs on ${TRIGGER_META[trigger.kind].label.toLowerCase()}`;
    }
}

export default function WorkflowShow({
    workflow,
    runs: initialRuns,
    servers,
    services,
    projects,
    workflows,
    channels,
    certificates,
    dns_zones,
}: {
    workflow: Workflow;
    runs: WorkflowRun[];
    servers: PickerOption[];
    services: PickerOption[];
    projects: PickerOption[];
    workflows: PickerOption[];
    channels: PickerOption[];
    certificates: PickerOption[];
    dns_zones: PickerOption[];
}) {
    const [tab, setTab] = useState<Tab>('editor');
    const { runs, realtime } = useWorkflowRuns(workflow.id, workflow.user_id, initialRuns);
    const [graph, setGraph] = useState<WorkflowGraph>(workflow.graph);
    const [trigger, setTrigger] = useState<WorkflowTrigger>(workflow.trigger);
    const [sample, setSample] = useState(false);
    const beforeSample = useRef<WorkflowGraph>(workflow.graph);
    const [saving, setSaving] = useState(false);
    const [copied, setCopied] = useState(false);
    const [rotating, setRotating] = useState(false);
    const saved = useRef({ graph: workflow.graph, trigger: workflow.trigger });

    // What the server holds changes only when this page saves, so a reload keeps the open edits.
    useEffect(() => {
        saved.current = { graph: workflow.graph, trigger: workflow.trigger };
    }, [workflow.graph, workflow.trigger]);

    const dirty = !sameJson(graph, saved.current.graph) || !sameJson(trigger, saved.current.trigger);
    const url =
        trigger.kind === 'webhook' && workflow.trigger.kind === 'webhook' ? webhookUrl(workflow.webhook_hash) : null;
    const activeRun = runs.find((run) => isRunActive(run.status));
    const latest = runs[0];
    const statuses = useMemo(() => {
        const map: Record<string, StepStatus> = {};
        latest?.steps.forEach((step) => (map[step.node_id] = step.status));
        return map;
    }, [latest]);
    const nodeNames = useMemo(
        () =>
            Object.fromEntries(
                graph.nodes.map((node) => [node.id, `${NODE_META[node.config.kind].label} · ${node.id}`]),
            ),
        [graph.nodes],
    );

    useEffect(() => {
        setPageContext({
            label: 'Workflows',
            backHref: '/workflows',
            items: [
                { id: 'editor', label: 'Editor', icon: WorkflowIcon },
                { id: 'runs', label: 'Runs', icon: History },
            ],
            active: tab,
            onSelect: (id) => setTab(id as Tab),
        });
        return () => setPageContext(null);
    }, [tab]);

    const toggleSample = (on: boolean) => {
        if (on) beforeSample.current = graph;
        const next = on ? SAMPLE_GRAPH : beforeSample.current;
        setSample(on);
        setGraph(next);
    };

    const exportJson = async () => {
        const response = await fetch(`/workflows/${workflow.id}/export`, {
            headers: { Accept: 'application/json' },
        });
        if (!response.ok) {
            toast.error('Could not export the workflow.');
            return;
        }
        const blob = new Blob([JSON.stringify(await response.json(), null, 2)], {
            type: 'application/json',
        });
        const link = document.createElement('a');
        link.href = URL.createObjectURL(blob);
        link.download = `${
            workflow.name
                .toLowerCase()
                .replace(/[^a-z0-9]+/g, '-')
                .replace(/^-|-$/g, '') || 'workflow'
        }.json`;
        link.click();
        URL.revokeObjectURL(link.href);
    };

    const save = () => {
        setSaving(true);
        router.patch(
            `/workflows/${workflow.id}`,
            { graph, trigger },
            {
                preserveScroll: true,
                preserveState: true,
                onSuccess: () => {
                    saved.current = { graph, trigger };
                },
                onError: (errors) => toast.error(Object.values(errors).join(' ') || 'Could not save the workflow.'),
                onFinish: () => setSaving(false),
            },
        );
    };

    return (
        <>
            <Head title={`${workflow.name} · Workflows`} />
            {realtime}
            <SectionHeader
                title={workflow.name}
                description={
                    workflow.description
                        ? `${workflow.description} · ${triggerSummary(workflow.trigger)}`
                        : triggerSummary(workflow.trigger)
                }
                action={
                    <>
                        {tab === 'editor' && (
                            <>
                                <IconAction
                                    label={sample ? 'Hide sample workflow' : 'Show sample workflow'}
                                    active={sample}
                                    onClick={() => toggleSample(!sample)}
                                >
                                    <FlaskConical />
                                </IconAction>
                                {url && (
                                    <>
                                        <IconAction
                                            label="Copy webhook URL"
                                            onClick={() => {
                                                void navigator.clipboard.writeText(url);
                                                setCopied(true);
                                                window.setTimeout(() => setCopied(false), 1500);
                                            }}
                                        >
                                            {copied ? <Check /> : <Copy />}
                                        </IconAction>
                                        <IconAction label="Rotate webhook URL" onClick={() => setRotating(true)}>
                                            <RefreshCw />
                                        </IconAction>
                                    </>
                                )}
                            </>
                        )}
                        <IconAction label="Export JSON" onClick={() => void exportJson()}>
                            <Download />
                        </IconAction>
                        <IconAction
                            label={workflow.enabled ? 'Pause workflow' : 'Enable workflow'}
                            onClick={() =>
                                router.patch(
                                    `/workflows/${workflow.id}`,
                                    { enabled: !workflow.enabled },
                                    { preserveScroll: true },
                                )
                            }
                        >
                            {workflow.enabled ? <Pause /> : <Power />}
                        </IconAction>
                        {activeRun ? (
                            <IconAction label="Cancel run" onClick={() => cancelRun(activeRun.id)}>
                                <Ban />
                            </IconAction>
                        ) : (
                            <IconAction
                                label={
                                    sample
                                        ? 'Hide the sample to run'
                                        : dirty
                                          ? 'Save your changes before running'
                                          : 'Run now'
                                }
                                disabled={dirty || sample}
                                onClick={() =>
                                    router.post(`/workflows/${workflow.id}/run`, {}, { preserveScroll: true })
                                }
                            >
                                <Play />
                            </IconAction>
                        )}
                        {tab === 'editor' && (
                            <IconAction
                                label={
                                    sample
                                        ? 'The sample cannot be saved over this workflow'
                                        : saving
                                          ? 'Saving…'
                                          : 'Save changes'
                                }
                                className={dirty && !sample ? 'text-primary hover:text-primary' : ''}
                                onClick={save}
                                disabled={!dirty || saving || sample}
                            >
                                <Check />
                            </IconAction>
                        )}
                    </>
                }
            />
            <div className="flex min-h-0 flex-1 flex-col gap-3">
                {tab === 'editor' ? (
                    <div className="h-[640px] overflow-hidden rounded-xl border border-border">
                        <WorkflowEditor
                            key={`${workflow.id}-${sample}`}
                            graph={graph}
                            servers={servers}
                            services={services}
                            projects={projects}
                            workflows={workflows}
                            channels={channels}
                            certificates={certificates}
                            dnsZones={dns_zones}
                            statuses={statuses}
                            lastRun={latest}
                            trigger={trigger}
                            webhookUrl={url}
                            onChange={setGraph}
                            onTriggerChange={setTrigger}
                        />
                    </div>
                ) : (
                    <WorkflowRuns runs={runs} nodeNames={nodeNames} />
                )}
            </div>
            <ConfirmDialog
                open={rotating}
                onClose={() => setRotating(false)}
                title="Rotate the webhook URL?"
                description="The current URL stops working immediately. Anything still calling it must be updated to the new URL."
                confirmLabel="Rotate URL"
                tone="default"
                onConfirm={() => {
                    router.post(
                        `/workflows/${workflow.id}/rotate-webhook`,
                        {},
                        {
                            preserveScroll: true,
                            preserveState: true,
                            onSuccess: () => setRotating(false),
                        },
                    );
                }}
            />
        </>
    );
}
