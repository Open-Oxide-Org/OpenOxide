import { Check, Copy, Trash2 } from 'lucide-react';
import { createContext, useContext, useEffect, useMemo, useState } from 'react';
import { CronScheduleInput } from '../shared/CronScheduleInput';
import { ExpandableField } from '../shared/ExpandableField';
import { SHEET_INPUT_CLS, SheetField } from '../shared/SheetFields';
import { TimezoneSelect } from '../shared/TimezoneSelect';
import { Button } from '../ui/button';
import { SearchSelect } from '../ui/search-select';
import { ServerOptionIcon } from '../OsLogo';
import { ProviderIcon } from '../notifications/providers';
import { ServiceIcon } from '../shared/ServiceIcon';
import { Asterisk, Bell, Box, Folder, Globe2, ShieldCheck, Workflow as WorkflowIcon } from 'lucide-react';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../ui/sheet';
import { YamlCodeEditor } from '../lazy';
import { type CodeLanguage, type TemplateVariable } from '../../lib/codemirror';
import { TabBar } from '../ui/tab-bar';
import { Textarea } from '../ui/textarea';
import { ConditionFields } from './ConditionFields';
import { NodeLastRun } from './NodeLastRun';
import {
    type DelayUnit,
    defaultTrigger,
    type DeployOutcome,
    type HttpMethod,
    NODE_META,
    type NodeConfig,
    type PickerOption,
    type ResourceKind,
    type ResourceTarget,
    RESOURCE_META,
    defaultTarget,
    type ServiceAction,
    TRIGGER_FIELDS,
    TRIGGER_KINDS,
    TRIGGER_META,
    type TriggerKind,
    type WorkflowRun,
    type WorkflowTrigger,
} from './types';

const TEMPLATE_HINT = 'Use {{trigger.field}} or {{steps.<node id>.output}} to read earlier values.';

const TemplateVariablesContext = createContext<TemplateVariable[]>([]);

function templateVariables(trigger: WorkflowTrigger, stepIds: string[]): TemplateVariable[] {
    const fields = TRIGGER_FIELDS[trigger.kind] ?? [];
    return [
        ...fields.map((field) => ({
            label: `trigger.${field}`,
            detail: 'trigger',
        })),
        ...stepIds.flatMap((id) => [
            { label: `steps.${id}.output`, detail: 'step output' },
            { label: `steps.${id}.status`, detail: 'step status' },
            { label: `steps.${id}.exit_code`, detail: 'step exit code' },
        ]),
        ...(stepIds.length === 0
            ? [
                  { label: 'steps.<node id>.output', detail: 'step output' },
                  { label: 'steps.<node id>.status', detail: 'step status' },
                  { label: 'steps.<node id>.exit_code', detail: 'step exit code' },
              ]
            : []),
    ];
}

/** A compact code editor that sits in a form like an input. */
function CodeField({
    label,
    language,
    value,
    onChange,
    placeholder,
    heightClass,
    lineNumbers = false,
}: {
    label: string;
    language: CodeLanguage;
    value: string;
    onChange: (value: string) => void;
    placeholder?: string;
    heightClass: string;
    lineNumbers?: boolean;
}) {
    const variables = useContext(TemplateVariablesContext);
    return (
        <ExpandableField
            label={label}
            render={(expanded) => (
                <div
                    className={`overflow-hidden bg-card ${
                        expanded
                            ? 'h-full'
                            : 'rounded-lg border border-input focus-within:border-ring focus-within:ring-3 focus-within:ring-ring/30'
                    }`}
                >
                    <YamlCodeEditor
                        language={language}
                        value={value}
                        onChange={onChange}
                        placeholder={placeholder}
                        lint={false}
                        templateVariables={variables}
                        lineNumbers={lineNumbers || expanded}
                        wrap
                        className={expanded ? 'h-full min-h-0 rounded-none border-0' : `${heightClass} min-h-0`}
                    />
                </div>
            )}
        />
    );
}

/** Keeps its own text so a half-typed header line is not dropped while the parsed headers change. */
function HeadersField({
    initial,
    onChange,
}: {
    initial: Record<string, string>;
    onChange: (headers: Record<string, string>) => void;
}) {
    const [text, setText] = useState(() => headersToText(initial));
    return (
        <CodeField
            label="Headers"
            language="headers"
            value={text}
            placeholder="Content-Type: application/json"
            heightClass="h-24"
            onChange={(next) => {
                setText(next);
                onChange(textToHeaders(next));
            }}
        />
    );
}

function Dot({ className }: { className: string }) {
    return (
        <span className="flex size-4 items-center justify-center">
            <span className={`size-2 rounded-full ${className}`} />
        </span>
    );
}

const METHODS: HttpMethod[] = ['get', 'post', 'put', 'patch', 'delete'];
const METHOD_DOT: Record<HttpMethod, string> = {
    get: 'bg-emerald-500',
    post: 'bg-sky-500',
    put: 'bg-amber-500',
    patch: 'bg-violet-500',
    delete: 'bg-rose-500',
};
const ACTION_DOT: Record<ServiceAction, string> = {
    start: 'bg-emerald-500',
    stop: 'bg-rose-500',
    restart: 'bg-amber-500',
};
const OUTCOME_DOT: Record<DeployOutcome, string> = {
    any: 'bg-muted-foreground/50',
    succeeded: 'bg-emerald-500',
    failed: 'bg-rose-500',
};
const UNITS: DelayUnit[] = ['seconds', 'minutes', 'hours'];
const TRIGGERS = TRIGGER_KINDS.map((kind) => ({
    value: kind,
    ...TRIGGER_META[kind],
}));
const SERVICE_ACTIONS: {
    value: ServiceAction;
    label: string;
    detail: string;
}[] = [
    { value: 'start', label: 'Start', detail: 'Bring a stopped service back up' },
    { value: 'stop', label: 'Stop', detail: 'Stop its containers' },
    { value: 'restart', label: 'Restart', detail: 'Restart its containers' },
];
const OUTCOMES: { value: DeployOutcome; label: string }[] = [
    { value: 'any', label: 'Succeeded or failed' },
    { value: 'succeeded', label: 'Succeeded' },
    { value: 'failed', label: 'Failed' },
];
const ANY = 'any';

const headersToText = (headers: Record<string, string>) =>
    Object.entries(headers)
        .map(([name, value]) => `${name}: ${value}`)
        .join('\n');

function textToHeaders(text: string): Record<string, string> {
    const headers: Record<string, string> = {};
    for (const line of text.split('\n')) {
        const at = line.indexOf(':');
        if (at > 0 && line.slice(0, at).trim()) headers[line.slice(0, at).trim()] = line.slice(at + 1).trim();
    }
    return headers;
}

function CopyUrl({ url }: { url: string }) {
    const [copied, setCopied] = useState(false);
    return (
        <div className="flex gap-2">
            <input readOnly value={url} aria-label="Webhook URL" className={`${SHEET_INPUT_CLS} font-mono text-xs`} />
            <Button
                type="button"
                variant="outline"
                size="icon"
                aria-label="Copy webhook URL"
                onClick={() => {
                    void navigator.clipboard.writeText(url);
                    setCopied(true);
                    window.setTimeout(() => setCopied(false), 1500);
                }}
            >
                {copied ? <Check /> : <Copy />}
            </Button>
        </div>
    );
}

type PickKind = 'service' | 'server' | 'channel' | 'project' | 'workflow';

export function NodeConfigSheet({
    nodeId,
    name,
    description,
    config,
    servers,
    services,
    channels,
    projects,
    workflows,
    certificates,
    dnsZones,
    trigger,
    webhookUrl,
    stepIds = [],
    steps = [],
    lastRun,
    onChange,
    onMetaChange,
    onTriggerChange,
    onDelete,
    onClose,
}: {
    nodeId: string | null;
    name: string;
    description: string;
    onMetaChange: (patch: { name?: string; description?: string }) => void;
    config: NodeConfig | null;
    servers: PickerOption[];
    services: PickerOption[];
    channels: PickerOption[];
    projects: PickerOption[];
    workflows: PickerOption[];
    certificates: PickerOption[];
    dnsZones: PickerOption[];
    trigger: WorkflowTrigger;
    webhookUrl: string | null;
    /** Ids of the other steps in the workflow, offered when typing `{{`. */
    stepIds?: string[];
    /** The other steps a condition can look at, with the titles shown on the canvas. */
    steps?: { id: string; label: string }[];
    /** The most recent run, so a step can show what it did last time. */
    lastRun?: WorkflowRun;
    onChange: (config: NodeConfig) => void;
    onTriggerChange: (trigger: WorkflowTrigger) => void;
    onDelete: () => void;
    onClose: () => void;
}) {
    const meta = config ? NODE_META[config.kind] : null;
    const [tab, setTab] = useState<'settings' | 'run'>('settings');
    useEffect(() => setTab('settings'), [nodeId]);
    const variables = useMemo(
        () =>
            templateVariables(
                trigger,
                stepIds.filter((id) => id !== nodeId),
            ),
        [trigger, stepIds, nodeId],
    );
    const iconOf = (kind: PickKind, option: PickerOption) => {
        switch (kind) {
            case 'service':
                return option.icon ? (
                    <ServiceIcon service={option.icon} className="size-4" />
                ) : (
                    <Box className="size-4" />
                );
            case 'server':
                return <ServerOptionIcon server={option} />;
            case 'channel':
                return <ProviderIcon kind={option.detail ?? ''} className="size-4" />;
            case 'project':
                return <Folder className="size-4 text-muted-foreground" />;
            case 'workflow':
                return <WorkflowIcon className="size-4 text-muted-foreground" />;
        }
    };
    const resourceOptions = (resource: ResourceKind) => {
        switch (resource) {
            case 'certificate':
                return certificates.map((option) => ({
                    value: String(option.id),
                    label: option.name,
                    detail: option.detail ?? undefined,
                    icon: <ShieldCheck className="size-4 text-muted-foreground" />,
                }));
            case 'dns_zone':
                return dnsZones.map((option) => ({
                    value: String(option.id),
                    label: option.name,
                    detail: option.detail ?? undefined,
                    icon: <Globe2 className="size-4 text-muted-foreground" />,
                }));
            case 'service':
                return pick('service', services);
            case 'panel_backup':
                return [];
        }
    };
    const pick = (kind: PickKind, options: PickerOption[]) =>
        options.map((option) => ({
            value: String(option.id),
            label: option.name,
            // A channel's detail is its provider kind, already shown by the logo.
            detail: (kind === 'channel' ? undefined : (option.detail ?? undefined)) as string | undefined,
            icon: iconOf(kind, option),
        }));
    /** A picker whose first choice leaves the filter off. */
    const anyOf = (kind: PickKind, options: PickerOption[]) => [
        {
            value: ANY,
            label: `Any ${kind}`,
            detail: 'In this workspace',
            icon: <Asterisk className="size-4 text-muted-foreground" />,
        },
        ...pick(kind, options),
    ];
    const scopeFields = (
        trigger: Exclude<WorkflowTrigger, { kind: 'manual' | 'schedule' | 'webhook' | 'server_offline' }>,
    ) => (
        <>
            <SheetField label="Service" hint="Leave on any to react to every service.">
                <SearchSelect
                    searchable
                    className="h-9"
                    aria-label="Service filter"
                    value={trigger.service_id ? String(trigger.service_id) : ANY}
                    options={anyOf('service', services)}
                    onValueChange={(value) =>
                        onTriggerChange({
                            ...trigger,
                            service_id: value === ANY ? null : Number(value),
                        })
                    }
                />
            </SheetField>
            <SheetField label="Project">
                <SearchSelect
                    searchable
                    className="h-9"
                    aria-label="Project filter"
                    value={trigger.project_id ? String(trigger.project_id) : ANY}
                    options={anyOf('project', projects)}
                    onValueChange={(value) =>
                        onTriggerChange({
                            ...trigger,
                            project_id: value === ANY ? null : Number(value),
                        })
                    }
                />
            </SheetField>
            <SheetField label="Server">
                <SearchSelect
                    searchable
                    className="h-9"
                    aria-label="Server filter"
                    value={trigger.server_id ? String(trigger.server_id) : ANY}
                    options={anyOf('server', servers)}
                    onValueChange={(value) =>
                        onTriggerChange({
                            ...trigger,
                            server_id: value === ANY ? null : Number(value),
                        })
                    }
                />
            </SheetField>
        </>
    );
    const serviceField = (value: number, onPick: (id: number) => void, hint?: string) => (
        <SheetField label="Service" hint={hint}>
            <SearchSelect
                searchable
                className="h-9"
                aria-label="Service"
                placeholder="Choose a service"
                value={value ? String(value) : ''}
                options={pick('service', services)}
                onValueChange={(picked) => onPick(Number(picked))}
            />
        </SheetField>
    );

    return (
        <TemplateVariablesContext.Provider value={variables}>
            <Sheet open={config !== null} onOpenChange={(open) => !open && onClose()}>
                <SheetContent side="right" className="sm:data-[side=right]:max-w-[640px]">
                    <SheetHeader>
                        <SheetTitle>{meta?.label}</SheetTitle>
                        <SheetDescription>
                            {meta?.hint} · <span className="font-mono">{nodeId}</span>
                        </SheetDescription>
                    </SheetHeader>
                    {nodeId && (
                        <div className="border-b border-border px-6 py-3">
                            <TabBar
                                tabs={[
                                    { id: 'settings', label: 'Settings' },
                                    { id: 'run', label: 'Last run' },
                                ]}
                                current={tab}
                                onSelect={setTab}
                            />
                        </div>
                    )}
                    {nodeId && tab === 'run' && (
                        <div className="flex flex-1 flex-col overflow-y-auto px-6 py-4">
                            <NodeLastRun nodeId={nodeId} run={lastRun} />
                        </div>
                    )}
                    <div
                        className={`flex flex-1 flex-col gap-4 overflow-y-auto px-6 py-4 ${tab === 'run' ? 'hidden' : ''}`}
                    >
                        <SheetField label="Name" hint="Shown as the step's title on the canvas." optional>
                            <input
                                value={name}
                                maxLength={80}
                                placeholder={meta?.label}
                                aria-label="Step name"
                                className={SHEET_INPUT_CLS}
                                onChange={(event) => onMetaChange({ name: event.target.value })}
                            />
                        </SheetField>
                        <SheetField
                            label="Description"
                            hint="What this step does, so others can follow the flow."
                            optional
                        >
                            <Textarea
                                value={description}
                                rows={2}
                                maxLength={300}
                                aria-label="Step description"
                                placeholder="e.g. Rebuild the image and restart the API"
                                onChange={(event) => onMetaChange({ description: event.target.value })}
                            />
                        </SheetField>
                        {config?.kind === 'trigger' && (
                            <>
                                <SheetField label="Starts when">
                                    <SearchSelect
                                        className="h-9"
                                        aria-label="Trigger type"
                                        value={trigger.kind}
                                        searchable={false}
                                        options={TRIGGERS}
                                        onValueChange={(kind) => onTriggerChange(defaultTrigger(kind as TriggerKind))}
                                    />
                                </SheetField>
                                {trigger.kind === 'schedule' && (
                                    <>
                                        <SheetField label="Cron expression">
                                            <CronScheduleInput
                                                value={trigger.cron}
                                                timezone={trigger.timezone ?? 'UTC'}
                                                onChange={(cron) => onTriggerChange({ ...trigger, cron })}
                                            />
                                        </SheetField>
                                        <SheetField label="Time zone">
                                            <TimezoneSelect
                                                value={trigger.timezone ?? 'UTC'}
                                                onChange={(zone) =>
                                                    onTriggerChange({
                                                        ...trigger,
                                                        timezone: zone === 'UTC' ? null : zone,
                                                    })
                                                }
                                            />
                                        </SheetField>
                                    </>
                                )}
                                {trigger.kind === 'deploy_finished' && (
                                    <>
                                        <SheetField label="Outcome">
                                            <SearchSelect
                                                className="h-9"
                                                aria-label="Deploy outcome"
                                                searchable={false}
                                                value={trigger.outcome}
                                                options={OUTCOMES.map((o) => ({
                                                    ...o,
                                                    icon: <Dot className={OUTCOME_DOT[o.value]} />,
                                                }))}
                                                onValueChange={(outcome) =>
                                                    onTriggerChange({
                                                        ...trigger,
                                                        outcome: outcome as DeployOutcome,
                                                    })
                                                }
                                            />
                                        </SheetField>
                                        {scopeFields(trigger)}
                                    </>
                                )}
                                {trigger.kind === 'git_push' && (
                                    <>
                                        <SheetField label="Branch" hint="Leave empty for any branch." optional>
                                            <input
                                                value={trigger.branch ?? ''}
                                                className={SHEET_INPUT_CLS}
                                                placeholder="main"
                                                onChange={(event) =>
                                                    onTriggerChange({
                                                        ...trigger,
                                                        branch: event.target.value || null,
                                                    })
                                                }
                                            />
                                        </SheetField>
                                        {scopeFields(trigger)}
                                    </>
                                )}
                                {(trigger.kind === 'service_down' || trigger.kind === 'backup_failed') &&
                                    scopeFields(trigger)}
                                {trigger.kind === 'server_offline' && (
                                    <SheetField label="Server" hint="Leave on any to react to every server.">
                                        <SearchSelect
                                            searchable
                                            className="h-9"
                                            aria-label="Server filter"
                                            value={trigger.server_id ? String(trigger.server_id) : ANY}
                                            options={anyOf('server', servers)}
                                            onValueChange={(value) =>
                                                onTriggerChange({
                                                    ...trigger,
                                                    server_id: value === ANY ? null : Number(value),
                                                })
                                            }
                                        />
                                    </SheetField>
                                )}
                                {TRIGGER_FIELDS[trigger.kind] && (
                                    <p className="text-xs text-muted-foreground">
                                        Available to nodes as{' '}
                                        {TRIGGER_FIELDS[trigger.kind]!.map((field) => (
                                            <code key={field} className="mr-1 font-mono">{`{{trigger.${field}}}`}</code>
                                        ))}
                                    </p>
                                )}
                                {trigger.kind === 'webhook' && (
                                    <SheetField
                                        label="Webhook URL"
                                        hint="POST JSON here; the body is available as {{trigger.*}}."
                                    >
                                        {webhookUrl ? (
                                            <CopyUrl url={webhookUrl} />
                                        ) : (
                                            <p className="text-xs text-muted-foreground">
                                                Save the workflow to get its URL.
                                            </p>
                                        )}
                                    </SheetField>
                                )}
                            </>
                        )}

                        {config?.kind === 'run_command' && (
                            <>
                                <SheetField label="Server">
                                    <SearchSelect
                                        className="h-9"
                                        aria-label="Server"
                                        searchable
                                        value={config.server_id === null ? '' : String(config.server_id)}
                                        placeholder="Choose a server"
                                        options={pick('server', servers)}
                                        onValueChange={(value) => onChange({ ...config, server_id: Number(value) })}
                                    />
                                </SheetField>
                                <SheetField
                                    label="Command"
                                    hint={`${TEMPLATE_HINT} A value is passed as text and never runs as code.`}
                                >
                                    <CodeField
                                        label="Command"
                                        language="shell"
                                        value={config.command}
                                        placeholder="echo hello"
                                        heightClass="h-44"
                                        lineNumbers
                                        onChange={(command) => onChange({ ...config, command })}
                                    />
                                </SheetField>
                                <SheetField label="Timeout (seconds)">
                                    <input
                                        type="number"
                                        min={1}
                                        value={config.timeout_secs}
                                        className={SHEET_INPUT_CLS}
                                        onChange={(event) =>
                                            onChange({
                                                ...config,
                                                timeout_secs: Math.min(
                                                    3600,
                                                    Math.max(1, Math.round(Number(event.target.value)) || 1),
                                                ),
                                            })
                                        }
                                    />
                                </SheetField>
                            </>
                        )}

                        {config?.kind === 'deploy_service' && (
                            <SheetField label="Service" hint="The workflow waits until the deployment finishes.">
                                <SearchSelect
                                    searchable
                                    className="h-9"
                                    aria-label="Service"
                                    placeholder="Choose a service"
                                    value={config.service_id ? String(config.service_id) : ''}
                                    options={pick('service', services)}
                                    onValueChange={(value) => onChange({ ...config, service_id: Number(value) })}
                                />
                            </SheetField>
                        )}

                        {config?.kind === 'http_request' && (
                            <>
                                <SheetField label="Method">
                                    <SearchSelect
                                        className="h-9"
                                        aria-label="Method"
                                        searchable={false}
                                        value={config.method}
                                        options={METHODS.map((method) => ({
                                            value: method,
                                            label: method.toUpperCase(),
                                            icon: <Dot className={METHOD_DOT[method]} />,
                                        }))}
                                        onValueChange={(method) =>
                                            onChange({ ...config, method: method as HttpMethod })
                                        }
                                    />
                                </SheetField>
                                <SheetField label="URL" hint={TEMPLATE_HINT}>
                                    <input
                                        value={config.url}
                                        className={SHEET_INPUT_CLS}
                                        placeholder="https://example.com/hook"
                                        onChange={(event) => onChange({ ...config, url: event.target.value })}
                                    />
                                </SheetField>
                                <SheetField label="Headers" hint="One per line, as Name: value." optional>
                                    <HeadersField
                                        key={nodeId}
                                        initial={config.headers}
                                        onChange={(headers) => onChange({ ...config, headers })}
                                    />
                                </SheetField>
                                <SheetField label="Body" optional>
                                    <CodeField
                                        label="Body"
                                        language="json"
                                        value={config.body ?? ''}
                                        placeholder={'{ "key": "{{trigger.field}}" }'}
                                        heightClass="h-36"
                                        onChange={(body) => onChange({ ...config, body: body || null })}
                                    />
                                </SheetField>
                            </>
                        )}

                        {config?.kind === 'condition' && (
                            <ConditionFields
                                key={nodeId}
                                config={config}
                                steps={steps}
                                trigger={trigger}
                                onChange={onChange}
                            />
                        )}

                        {config?.kind === 'delay' && (
                            <>
                                <div className="grid grid-cols-2 gap-3">
                                    <SheetField label="Wait for">
                                        <input
                                            type="number"
                                            min={0}
                                            value={config.amount}
                                            className={SHEET_INPUT_CLS}
                                            onChange={(event) =>
                                                onChange({
                                                    ...config,
                                                    amount: Math.max(0, Math.round(Number(event.target.value)) || 0),
                                                })
                                            }
                                        />
                                    </SheetField>
                                    <SheetField label="Unit">
                                        <SearchSelect
                                            className="h-9"
                                            aria-label="Unit"
                                            searchable={false}
                                            value={config.unit}
                                            options={UNITS.map((unit) => ({
                                                value: unit,
                                                label: unit,
                                            }))}
                                            onValueChange={(unit) => onChange({ ...config, unit: unit as DelayUnit })}
                                        />
                                    </SheetField>
                                </div>
                                {config.amount * { seconds: 1, minutes: 60, hours: 3600 }[config.unit] > 10 && (
                                    <p className="text-xs text-muted-foreground">
                                        Waits longer than 10 seconds are saved with the run: no worker is held, and the
                                        run resumes by itself, even after the panel restarts.
                                    </p>
                                )}
                            </>
                        )}

                        {config?.kind === 'service_control' && (
                            <>
                                {serviceField(config.service_id, (service_id) => onChange({ ...config, service_id }))}
                                <SheetField label="Action" hint="A Swarm service is started by deploying it.">
                                    <SearchSelect
                                        className="h-9"
                                        aria-label="Action"
                                        searchable={false}
                                        value={config.action}
                                        options={SERVICE_ACTIONS.map((a) => ({
                                            ...a,
                                            icon: <Dot className={ACTION_DOT[a.value]} />,
                                        }))}
                                        onValueChange={(action) =>
                                            onChange({ ...config, action: action as ServiceAction })
                                        }
                                    />
                                </SheetField>
                            </>
                        )}

                        {config?.kind === 'backup_service' &&
                            serviceField(
                                config.service_id,
                                (service_id) => onChange({ ...config, service_id }),
                                'Runs every backup rule of the service and waits for them.',
                            )}

                        {config?.kind === 'swarm_scale' && (
                            <>
                                {serviceField(config.service_id, (service_id) => onChange({ ...config, service_id }))}
                                <SheetField label="Replicas">
                                    <input
                                        type="number"
                                        min={0}
                                        value={config.replicas}
                                        className={SHEET_INPUT_CLS}
                                        onChange={(event) =>
                                            onChange({
                                                ...config,
                                                replicas: Math.max(0, Math.floor(Number(event.target.value) || 0)),
                                            })
                                        }
                                    />
                                </SheetField>
                            </>
                        )}

                        {config?.kind === 'run_workflow' && (
                            <SheetField
                                label="Workflow"
                                hint="It runs to the end inside this step. A workflow cannot call itself, and chains stop five deep."
                            >
                                <SearchSelect
                                    searchable
                                    className="h-9"
                                    aria-label="Workflow"
                                    placeholder="Choose a workflow"
                                    value={config.workflow_id ? String(config.workflow_id) : ''}
                                    options={pick('workflow', workflows)}
                                    onValueChange={(value) => onChange({ ...config, workflow_id: Number(value) })}
                                />
                            </SheetField>
                        )}

                        {config?.kind === 'resource_action' && (
                            <>
                                <SheetField label="Resource">
                                    <SearchSelect
                                        searchable
                                        className="h-9"
                                        aria-label="Resource"
                                        value={config.target.resource}
                                        options={(Object.keys(RESOURCE_META) as ResourceKind[]).map((resource) => {
                                            const meta = RESOURCE_META[resource];
                                            return {
                                                value: resource,
                                                label: meta.label,
                                                detail: meta.hint,
                                                icon: <meta.icon className="size-4 text-muted-foreground" />,
                                            };
                                        })}
                                        onValueChange={(value) =>
                                            onChange({
                                                ...config,
                                                target: defaultTarget(value as ResourceKind),
                                            })
                                        }
                                    />
                                </SheetField>
                                {config.target.resource !== 'panel_backup' && (
                                    <SheetField label={RESOURCE_META[config.target.resource].label}>
                                        <SearchSelect
                                            searchable
                                            className="h-9"
                                            aria-label={RESOURCE_META[config.target.resource].label}
                                            placeholder={`Choose a ${RESOURCE_META[config.target.resource].label.toLowerCase()}`}
                                            value={config.target.id ? String(config.target.id) : ''}
                                            options={resourceOptions(config.target.resource)}
                                            onValueChange={(value) =>
                                                onChange({
                                                    ...config,
                                                    target: {
                                                        ...config.target,
                                                        id: Number(value),
                                                    } as ResourceTarget,
                                                })
                                            }
                                        />
                                    </SheetField>
                                )}
                                <SheetField label="Action">
                                    <SearchSelect
                                        searchable
                                        className="h-9"
                                        aria-label="Action"
                                        value={config.target.action}
                                        options={[
                                            {
                                                value: config.target.action,
                                                label: RESOURCE_META[config.target.resource].action,
                                                detail: RESOURCE_META[config.target.resource].hint,
                                            },
                                        ]}
                                        onValueChange={() => {}}
                                    />
                                </SheetField>
                            </>
                        )}

                        {config?.kind === 'notify' && (
                            <>
                                <SheetField label="Channel">
                                    <SearchSelect
                                        className="h-9"
                                        aria-label="Channel"
                                        searchable
                                        value={config.channel_id === null ? 'inbox' : String(config.channel_id)}
                                        options={[
                                            {
                                                value: 'inbox',
                                                label: 'Panel inbox',
                                                detail: 'In-app notification',
                                                icon: <Bell className="size-4 text-muted-foreground" />,
                                            },
                                            ...pick('channel', channels),
                                        ]}
                                        onValueChange={(value) =>
                                            onChange({
                                                ...config,
                                                channel_id: value === 'inbox' ? null : Number(value),
                                            })
                                        }
                                    />
                                </SheetField>
                                <SheetField label="Title" hint={TEMPLATE_HINT}>
                                    <input
                                        value={config.title}
                                        className={SHEET_INPUT_CLS}
                                        onChange={(event) => onChange({ ...config, title: event.target.value })}
                                    />
                                </SheetField>
                                <SheetField label="Message">
                                    <ExpandableField
                                        label="Message"
                                        render={(expanded) => (
                                            <Textarea
                                                value={config.message}
                                                rows={4}
                                                className={
                                                    expanded ? 'h-full resize-none rounded-none border-0' : 'pr-8'
                                                }
                                                onChange={(event) =>
                                                    onChange({ ...config, message: event.target.value })
                                                }
                                            />
                                        )}
                                    />
                                </SheetField>
                            </>
                        )}
                    </div>
                    {config && config.kind !== 'trigger' && (
                        <SheetFooter>
                            <Button
                                type="button"
                                variant="ghost"
                                size="icon"
                                aria-label="Remove node"
                                title="Remove node"
                                className="mr-auto text-muted-foreground hover:text-destructive"
                                onClick={onDelete}
                            >
                                <Trash2 />
                            </Button>
                            <Button type="button" onClick={onClose}>
                                Done
                            </Button>
                        </SheetFooter>
                    )}
                </SheetContent>
            </Sheet>
        </TemplateVariablesContext.Provider>
    );
}
