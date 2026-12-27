import { Head, router, useForm } from '@inertiajs/react';
import {
    CheckCircle2,
    CircleDot,
    Clock,
    ExternalLink,
    FileUp,
    History,
    GitBranch,
    LayoutTemplate,
    type LucideIcon,
    MousePointerClick,
    PauseCircle,
    Pause,
    Play,
    Webhook,
    Workflow as WorkflowIcon,
    XCircle,
    Zap,
} from 'lucide-react';
import { type FormEvent, useMemo, useRef, useState } from 'react';
import {
    CardBody,
    CardFooter,
    CardHeader,
    CardMenu,
    ConfirmDialog,
    FilterMenu,
    ClearFilters,
    HeaderCreate,
    RowMenu,
    SectionHeader,
    Toolbar,
    ToolbarSearch,
    ListRegion,
    ViewCard,
    ViewGrid,
    ViewToggle,
    useViewMode,
} from '../components/ListKit';
import { DotLabel } from '../components/servers/swarmShared';
import { FormErrors } from '../components/shared/FormErrors';
import { SHEET_INPUT_CLS, SheetField } from '../components/shared/SheetFields';
import { Button } from '../components/ui/button';
import { DropdownMenuItem } from '../components/ui/dropdown';
import { SearchSelect } from '../components/ui/search-select';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../components/ui/sheet';
import { DataTable, PaginationFooter, TableEmpty, Td, Th, Tr, usePagination } from '../components/ui/table';
import {
    isRunActive,
    type PickerOption,
    TRIGGER_META,
    type Workflow,
    type WorkflowTemplate,
} from '../components/workflows/types';
import { toast } from '../lib/toast';
import { formatWhen, fullDate } from '../lib/deployment-format';
import { describeCron } from '../lib/cron';

const STATE_OPTIONS = [
    {
        value: 'all',
        label: 'Any state',
        icon: <CircleDot className="size-4 text-muted-foreground" />,
    },
    {
        value: 'active',
        label: 'Active',
        icon: <CheckCircle2 className="size-4 text-emerald-600" />,
    },
    {
        value: 'paused',
        label: 'Paused',
        icon: <PauseCircle className="size-4 text-muted-foreground" />,
    },
];

const RUN_OPTIONS = [
    {
        value: 'all',
        label: 'Any last run',
        icon: <History className="size-4 text-muted-foreground" />,
    },
    {
        value: 'succeeded',
        label: 'Succeeded',
        icon: <CheckCircle2 className="size-4 text-emerald-600" />,
    },
    {
        value: 'failed',
        label: 'Failed',
        icon: <XCircle className="size-4 text-red-500" />,
    },
    {
        value: 'never',
        label: 'Never run',
        icon: <Clock className="size-4 text-muted-foreground" />,
    },
];

const RUN_TONE = {
    queued: 'warning',
    running: 'info',
    waiting: 'warning',
    succeeded: 'success',
    failed: 'danger',
    cancelled: 'muted',
} as const;

function triggerLabel(workflow: Workflow): string {
    const trigger = workflow.trigger;
    if (trigger.kind === 'schedule') return describeCron(trigger.cron, trigger.timezone ?? 'UTC') ?? trigger.cron;
    return TRIGGER_META[trigger.kind].label;
}

function triggerIcon({ trigger }: Workflow): LucideIcon {
    switch (trigger.kind) {
        case 'manual':
            return MousePointerClick;
        case 'schedule':
            return Clock;
        case 'webhook':
            return Webhook;
        default:
            return Zap;
    }
}

/** Steps the workflow runs after its trigger. */
function stepCount(workflow: Workflow): number {
    return workflow.graph.nodes.filter((node) => node.config.kind !== 'trigger').length;
}

function StateLabel({ workflow }: { workflow: Workflow }) {
    return (
        <DotLabel tone={workflow.enabled ? 'success' : 'muted'} className="text-xs text-foreground">
            {workflow.enabled ? 'Active' : 'Paused'}
        </DotLabel>
    );
}

const BLANK = 'blank';

export default function Workflows({
    workflows,
    templates,
    services,
}: {
    workflows: Workflow[];
    templates: WorkflowTemplate[];
    services: PickerOption[];
}) {
    const [view, setView] = useViewMode('workflows', 'grid');
    const [search, setSearch] = useState('');
    const [state, setState] = useState('all');
    const [run, setRun] = useState('all');
    const [creating, setCreating] = useState(false);
    const [deleteTarget, setDeleteTarget] = useState<Workflow | null>(null);
    const { data, setData, post, processing, errors, reset, clearErrors } = useForm({ name: '', description: '' });
    const [template, setTemplate] = useState(BLANK);
    const [serviceId, setServiceId] = useState('');
    const [templateError, setTemplateError] = useState<string>();
    const [importing, setImporting] = useState(false);
    const fileInput = useRef<HTMLInputElement>(null);
    const chosen = templates.find((candidate) => candidate.id === template);

    const visible = useMemo(() => {
        const query = search.trim().toLowerCase();
        return workflows.filter((workflow) => {
            if (state !== 'all' && (state === 'active') !== workflow.enabled) return false;
            if (run === 'never' ? workflow.last_status !== null : run !== 'all' && workflow.last_status !== run)
                return false;
            return !query || `${workflow.name} ${workflow.description ?? ''}`.toLowerCase().includes(query);
        });
    }, [workflows, state, run, search]);
    const pagination = usePagination(visible, 'workflows');
    const filtered = state !== 'all' || run !== 'all' || search !== '';

    const submit = (event: FormEvent) => {
        event.preventDefault();
        setTemplateError(undefined);
        if (chosen) {
            router.post(
                '/workflow-templates',
                {
                    template: chosen.id,
                    service_id: chosen.needs_service ? Number(serviceId) : null,
                },
                {
                    onStart: () => setImporting(true),
                    onFinish: () => setImporting(false),
                    onSuccess: () => setCreating(false),
                    onError: (problems) => setTemplateError(Object.values(problems).join(' ')),
                },
            );
            return;
        }
        post('/workflows', { onSuccess: () => setCreating(false) });
    };

    const importFile = async (file: File) => {
        let parsed: unknown;
        try {
            parsed = JSON.parse(await file.text());
        } catch {
            toast.error('That file is not valid JSON.');
            return;
        }
        router.post(
            '/workflows/import',
            { export: parsed as never },
            {
                onStart: () => setImporting(true),
                onFinish: () => setImporting(false),
                onError: (problems) => toast.error(Object.values(problems).join(' ')),
            },
        );
    };

    const items = (workflow: Workflow) => (
        <>
            <DropdownMenuItem onClick={() => router.visit(`/workflows/${workflow.id}`)} className="gap-2 text-xs">
                <ExternalLink className="size-3.5" /> Open
            </DropdownMenuItem>
            <DropdownMenuItem
                disabled={isRunActive(workflow.last_status)}
                onClick={() => router.post(`/workflows/${workflow.id}/run`, {}, { preserveScroll: true })}
                className="gap-2 text-xs"
            >
                <Play className="size-3.5" /> Run now
            </DropdownMenuItem>
            <DropdownMenuItem
                onClick={() =>
                    router.patch(`/workflows/${workflow.id}`, { enabled: !workflow.enabled }, { preserveScroll: true })
                }
                className="gap-2 text-xs"
            >
                <Pause className="size-3.5" /> {workflow.enabled ? 'Pause' : 'Enable'}
            </DropdownMenuItem>
        </>
    );

    return (
        <>
            <Head title="Workflows" />
            <SectionHeader
                title="Workflows"
                description="Chain commands, deployments, requests and notifications into one automated flow."
                action={
                    <>
                        <input
                            ref={fileInput}
                            type="file"
                            accept="application/json,.json"
                            className="hidden"
                            aria-label="Workflow JSON file"
                            onChange={(event) => {
                                const file = event.target.files?.[0];
                                event.target.value = '';
                                if (file) void importFile(file);
                            }}
                        />
                        <Button
                            variant="outline"
                            className="h-9 gap-1.5"
                            disabled={importing}
                            onClick={() => fileInput.current?.click()}
                        >
                            <FileUp className="size-3.5" />
                            Import JSON
                        </Button>
                        <HeaderCreate
                            label="New workflow"
                            onClick={() => {
                                reset();
                                clearErrors();
                                setTemplate(BLANK);
                                setServiceId('');
                                setCreating(true);
                            }}
                        />
                    </>
                }
            />
            <Toolbar action={<ViewToggle view={view} onChange={setView} />}>
                <ToolbarSearch value={search} onChange={setSearch} placeholder="Search Workflows" />
                <FilterMenu title="State" value={state} options={STATE_OPTIONS} onChange={setState} />
                <FilterMenu title="Last run" value={run} options={RUN_OPTIONS} onChange={setRun} />
                {filtered && (
                    <ClearFilters
                        onClick={() => {
                            setState('all');
                            setRun('all');
                            setSearch('');
                        }}
                    />
                )}
            </Toolbar>
            <ListRegion>
                {visible.length === 0 ? (
                    <TableEmpty
                        icon={<WorkflowIcon className="size-8" />}
                        title="No workflows found"
                        hint="Build a flow that deploys, calls a URL, branches on the result and notifies you."
                    />
                ) : view === 'grid' ? (
                    <ViewGrid>
                        {visible.map((workflow) => {
                            const steps = stepCount(workflow);
                            const trigger = triggerLabel(workflow);
                            const TriggerIcon = triggerIcon(workflow);
                            return (
                                <ViewCard key={workflow.id} onClick={() => router.visit(`/workflows/${workflow.id}`)}>
                                    <CardHeader
                                        icon={
                                            <div
                                                className="flex size-9 shrink-0 items-center justify-center rounded-full border bg-background text-muted-foreground"
                                                title={trigger}
                                            >
                                                <TriggerIcon aria-hidden className="size-4" />
                                            </div>
                                        }
                                        title={workflow.name}
                                        subtitle={workflow.description || 'No description'}
                                    >
                                        <CardMenu label={workflow.name} onDelete={() => setDeleteTarget(workflow)}>
                                            {items(workflow)}
                                        </CardMenu>
                                    </CardHeader>
                                    <CardBody className="flex items-end justify-between gap-3 pt-1">
                                        <span className="min-w-0 truncate" title={trigger}>
                                            {trigger}
                                        </span>
                                        <span className="flex shrink-0 items-center gap-1.5 tabular-nums">
                                            <GitBranch aria-hidden className="size-3.5 shrink-0" />
                                            {steps} {steps === 1 ? 'step' : 'steps'}
                                        </span>
                                    </CardBody>
                                    <CardFooter>
                                        <StateLabel workflow={workflow} />
                                        <span className="ml-auto flex shrink-0 items-center gap-2">
                                            {workflow.last_status && (
                                                <DotLabel
                                                    tone={RUN_TONE[workflow.last_status]}
                                                    className="text-xs capitalize"
                                                >
                                                    {workflow.last_status}
                                                </DotLabel>
                                            )}
                                            <span
                                                className="flex items-center gap-1"
                                                title={
                                                    workflow.last_run_at
                                                        ? `Last run ${fullDate(workflow.last_run_at)}`
                                                        : undefined
                                                }
                                            >
                                                <History aria-hidden className="size-3 shrink-0" />
                                                {workflow.last_run_at ? formatWhen(workflow.last_run_at) : 'Never run'}
                                            </span>
                                        </span>
                                    </CardFooter>
                                </ViewCard>
                            );
                        })}
                    </ViewGrid>
                ) : (
                    <DataTable
                        storageKey="workflows-columns"
                        head={
                            <>
                                <Th first>Name</Th>
                                <Th width={170} className="max-md:hidden">
                                    Trigger
                                </Th>
                                <Th align="right" width={80} className="max-lg:hidden">
                                    Steps
                                </Th>
                                <Th width={110}>State</Th>
                                <Th width={120}>Result</Th>
                                <Th width={130}>Last run</Th>
                                <Th width={170} className="max-lg:hidden">
                                    Next run
                                </Th>
                                <Th align="right" width={64}>
                                    Actions
                                </Th>
                            </>
                        }
                        footer={<PaginationFooter pagination={pagination} noun="workflow" />}
                    >
                        {pagination.paged.map((workflow) => (
                            <Tr key={workflow.id} onClick={() => router.visit(`/workflows/${workflow.id}`)}>
                                <Td first>
                                    <span className="flex min-w-0 flex-col">
                                        <span className="truncate text-sm font-medium text-foreground">
                                            {workflow.name}
                                        </span>
                                        {workflow.description && (
                                            <span className="truncate text-xs text-muted-foreground">
                                                {workflow.description}
                                            </span>
                                        )}
                                    </span>
                                </Td>
                                <Td muted className="max-md:hidden">
                                    <span className="truncate">{triggerLabel(workflow)}</span>
                                </Td>
                                <Td align="right" muted className="tabular-nums max-lg:hidden">
                                    {stepCount(workflow)}
                                </Td>
                                <Td>
                                    <StateLabel workflow={workflow} />
                                </Td>
                                <Td muted>
                                    {workflow.last_status ? (
                                        <DotLabel
                                            tone={RUN_TONE[workflow.last_status]}
                                            pulse={workflow.last_status === 'running'}
                                            className="text-xs capitalize"
                                        >
                                            {workflow.last_status}
                                        </DotLabel>
                                    ) : (
                                        'Never run'
                                    )}
                                </Td>
                                <Td muted>
                                    <span title={fullDate(workflow.last_run_at)}>
                                        {formatWhen(workflow.last_run_at)}
                                    </span>
                                </Td>
                                <Td muted className="max-lg:hidden">
                                    <span title={fullDate(workflow.next_run_at)}>
                                        {workflow.next_run_at ? formatWhen(workflow.next_run_at) : '—'}
                                    </span>
                                </Td>
                                <Td align="right">
                                    <RowMenu label={workflow.name} onDelete={() => setDeleteTarget(workflow)}>
                                        {items(workflow)}
                                    </RowMenu>
                                </Td>
                            </Tr>
                        ))}
                    </DataTable>
                )}
            </ListRegion>

            <Sheet open={creating} onOpenChange={(open) => !open && setCreating(false)}>
                <SheetContent>
                    <SheetHeader>
                        <SheetTitle>New workflow</SheetTitle>
                        <SheetDescription>
                            Start blank or from a ready-made template, then adjust it on the canvas.
                        </SheetDescription>
                    </SheetHeader>
                    <form id="workflow-form" onSubmit={submit} className="flex-1 space-y-4 overflow-y-auto px-6 py-5">
                        <SheetField label="Start from">
                            <div className="grid gap-2" role="radiogroup" aria-label="Start from">
                                {[
                                    {
                                        id: BLANK,
                                        name: 'Blank workflow',
                                        description: 'Build the flow yourself.',
                                    },
                                ]
                                    .concat(templates)
                                    .map((option) => (
                                        <button
                                            key={option.id}
                                            type="button"
                                            role="radio"
                                            aria-checked={template === option.id}
                                            onClick={() => setTemplate(option.id)}
                                            className={`flex items-start gap-3 rounded-lg border px-3 py-2.5 text-left transition-colors ${
                                                template === option.id
                                                    ? 'border-primary bg-primary/5'
                                                    : 'border-border hover:bg-accent/50'
                                            }`}
                                        >
                                            <LayoutTemplate className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
                                            <span className="flex min-w-0 flex-col">
                                                <span className="text-sm font-medium text-foreground">
                                                    {option.name}
                                                </span>
                                                <span className="text-xs text-muted-foreground">
                                                    {option.description}
                                                </span>
                                            </span>
                                        </button>
                                    ))}
                            </div>
                        </SheetField>
                        {chosen?.needs_service && (
                            <SheetField label="Service" htmlFor="template-service" error={templateError}>
                                <SearchSelect
                                    id="template-service"
                                    className="h-9"
                                    aria-label="Service"
                                    placeholder="Choose a service"
                                    value={serviceId}
                                    options={services.map((service) => ({
                                        value: String(service.id),
                                        label: service.name,
                                        detail: service.detail ?? undefined,
                                    }))}
                                    onValueChange={setServiceId}
                                />
                            </SheetField>
                        )}
                        {!chosen && (
                            <>
                                <SheetField label="Name" htmlFor="workflow-name" error={errors.name}>
                                    <input
                                        id="workflow-name"
                                        autoFocus
                                        required
                                        maxLength={120}
                                        placeholder="Deploy and notify"
                                        value={data.name}
                                        onChange={(event) => setData('name', event.target.value)}
                                        className={SHEET_INPUT_CLS}
                                    />
                                </SheetField>
                                <SheetField label="Description" htmlFor="workflow-description" optional>
                                    <input
                                        id="workflow-description"
                                        maxLength={500}
                                        value={data.description}
                                        onChange={(event) => setData('description', event.target.value)}
                                        className={SHEET_INPUT_CLS}
                                    />
                                </SheetField>
                            </>
                        )}
                    </form>
                    <FormErrors
                        errors={{
                            ...errors,
                            name: undefined,
                            template: chosen?.needs_service ? undefined : templateError,
                        }}
                    />
                    <SheetFooter>
                        <Button
                            type="submit"
                            form="workflow-form"
                            disabled={
                                processing ||
                                importing ||
                                (chosen ? chosen.needs_service && !serviceId : !data.name.trim())
                            }
                            className="h-10 px-5"
                        >
                            {processing || importing ? 'Creating…' : 'Create'}
                        </Button>
                    </SheetFooter>
                </SheetContent>
            </Sheet>

            <ConfirmDialog
                open={!!deleteTarget}
                onClose={() => setDeleteTarget(null)}
                title={`Delete "${deleteTarget?.name}"?`}
                description="The workflow and its run history will be removed permanently."
                confirmLabel="Delete"
                onConfirm={() => {
                    if (!deleteTarget) return;
                    router.delete(`/workflows/${deleteTarget.id}`, {
                        preserveScroll: true,
                        onSuccess: () => setDeleteTarget(null),
                    });
                }}
            />
        </>
    );
}
