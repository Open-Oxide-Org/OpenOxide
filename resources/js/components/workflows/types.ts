import type { ServiceIconSource } from '../shared/ServiceIcon';
import {
    Bell,
    DatabaseBackup,
    GitBranch,
    Globe2,
    ShieldCheck,
    Wrench,
    Globe,
    Layers,
    Power,
    Rocket,
    SquareTerminal,
    Timer,
    Workflow as WorkflowIcon,
    Zap,
    type LucideIcon,
} from 'lucide-react';

export type Port = 'next' | 'true' | 'false' | 'error';
export type HttpMethod = 'get' | 'post' | 'put' | 'patch' | 'delete';
export type ConditionOperator =
    | 'equals'
    | 'not_equals'
    | 'contains'
    | 'non_empty'
    | 'exit_code_zero'
    | 'empty'
    | 'starts_with'
    | 'ends_with'
    | 'greater_than'
    | 'less_than';
export type DelayUnit = 'seconds' | 'minutes' | 'hours';
export type ServiceAction = 'start' | 'stop' | 'restart';
export type DeployOutcome = 'any' | 'succeeded' | 'failed';

export type NodeConfig =
    | { kind: 'trigger' }
    | {
          kind: 'run_command';
          server_id: number | null;
          command: string;
          timeout_secs: number;
      }
    | { kind: 'deploy_service'; service_id: number }
    | {
          kind: 'http_request';
          method: HttpMethod;
          url: string;
          headers: Record<string, string>;
          body: string | null;
      }
    | {
          kind: 'condition';
          left: string;
          operator: ConditionOperator;
          right: string;
      }
    | { kind: 'delay'; amount: number; unit: DelayUnit }
    | {
          kind: 'notify';
          channel_id: number | null;
          title: string;
          message: string;
      }
    | { kind: 'service_control'; service_id: number; action: ServiceAction }
    | { kind: 'backup_service'; service_id: number }
    | { kind: 'swarm_scale'; service_id: number; replicas: number }
    | { kind: 'run_workflow'; workflow_id: number }
    | { kind: 'resource_action'; target: ResourceTarget };

export type ResourceTarget =
    | { resource: 'certificate'; id: number; action: 'renew' }
    | { resource: 'dns_zone'; id: number; action: 'sync_records' }
    | { resource: 'service'; id: number; action: 'rollback' }
    | { resource: 'panel_backup'; action: 'run' };

export type ResourceKind = ResourceTarget['resource'];

export type NodeKind = NodeConfig['kind'];

export type GraphNode = {
    id: string;
    config: NodeConfig;
    /** Custom card title; the step kind names the card when empty. */
    name?: string;
    /** What the step does, shown on the card in place of the auto summary. */
    description?: string;
    position: { x: number; y: number } | null;
};

export type GraphEdge = {
    source: string;
    target: string;
    port: Port;
};

export type WorkflowGraph = {
    nodes: GraphNode[];
    edges: GraphEdge[];
};

/** Narrows an event trigger to one resource; an absent field matches any in the workspace. */
export type EventScope = {
    service_id?: number | null;
    server_id?: number | null;
    project_id?: number | null;
};

export type WorkflowTrigger =
    | { kind: 'manual' }
    | { kind: 'schedule'; cron: string; timezone: string | null }
    | { kind: 'webhook' }
    | ({ kind: 'deploy_finished'; outcome: DeployOutcome } & EventScope)
    | ({ kind: 'git_push'; branch: string | null } & EventScope)
    | ({ kind: 'service_down' } & EventScope)
    | ({ kind: 'backup_failed' } & EventScope)
    | { kind: 'server_offline'; server_id: number | null };

export type TriggerKind = WorkflowTrigger['kind'];

export type RunStatus = 'queued' | 'running' | 'waiting' | 'succeeded' | 'failed' | 'cancelled';
export type StepStatus = 'pending' | 'running' | 'waiting' | 'succeeded' | 'failed' | 'skipped';

export interface Workflow {
    id: number;
    user_id: number;
    name: string;
    description: string | null;
    trigger: WorkflowTrigger;
    graph: WorkflowGraph;
    enabled: boolean;
    webhook_hash: string | null;
    next_run_at: string | null;
    last_run_at: string | null;
    last_status: RunStatus | null;
}

export interface RunStep {
    node_id: string;
    kind: NodeKind;
    status: StepStatus;
    exit_code: number | null;
    started_at: string | null;
    finished_at: string | null;
}

export interface WorkflowRun {
    id: number;
    workflow_id: number;
    status: RunStatus;
    trigger_kind: TriggerKind | 'sub_workflow';
    wake_at: string | null;
    started_at: string | null;
    finished_at: string | null;
    created_at: string;
    steps: RunStep[];
}

export interface WorkflowTemplate {
    id: string;
    name: string;
    description: string;
    needs_service: boolean;
}

export interface PickerOption {
    id: number;
    name: string;
    detail: string | null;
    /** A service's own logo source; only service options carry it. */
    icon?: ServiceIconSource;
    /** A server's operating system, for its logo. */
    os_info?: string | null;
    /** Where the service's backup rule sends its dumps. */
    backup?: { destination: string; provider: string };
}

/** The `workflow.run` broadcast of a run or step that changed. */
export interface WorkflowRunEvent {
    workflow_id: number;
    run_id: number;
    status: RunStatus;
    run_status: RunStatus;
    /** The step that caused this event, when one did. */
    step_id: string | null;
    step_status: StepStatus | null;
    wake_at: string | null;
    started_at: string | null;
    finished_at: string | null;
    steps: RunStep[];
}

export const isRunActive = (status: string | null | undefined) =>
    status === 'queued' || status === 'running' || status === 'waiting';

export const NODE_META: Record<NodeKind, { label: string; hint: string; icon: LucideIcon; ports: Port[] }> = {
    trigger: {
        label: 'Trigger',
        hint: 'Where the workflow starts',
        icon: Zap,
        ports: ['next'],
    },
    run_command: {
        label: 'Run command',
        hint: 'Shell command on a server',
        icon: SquareTerminal,
        ports: ['next', 'error'],
    },
    deploy_service: {
        label: 'Deploy service',
        hint: 'Deploy and wait for it',
        icon: Rocket,
        ports: ['next', 'error'],
    },
    http_request: {
        label: 'HTTP request',
        hint: 'Call a URL',
        icon: Globe,
        ports: ['next', 'error'],
    },
    condition: {
        label: 'Condition',
        hint: 'Branch on a value',
        icon: GitBranch,
        ports: ['true', 'false'],
    },
    delay: {
        label: 'Delay',
        hint: 'Wait before continuing',
        icon: Timer,
        ports: ['next'],
    },
    notify: {
        label: 'Notify',
        hint: 'Send a notification',
        icon: Bell,
        ports: ['next'],
    },
    service_control: {
        label: 'Service control',
        hint: 'Start, stop or restart a service',
        icon: Power,
        ports: ['next', 'error'],
    },
    backup_service: {
        label: 'Back up service',
        hint: 'Run its backups and wait',
        icon: DatabaseBackup,
        ports: ['next', 'error'],
    },
    swarm_scale: {
        label: 'Swarm scale',
        hint: 'Set a Swarm service’s replicas',
        icon: Layers,
        ports: ['next', 'error'],
    },
    run_workflow: {
        label: 'Run workflow',
        hint: 'Run another workflow inside this one',
        icon: WorkflowIcon,
        ports: ['next', 'error'],
    },
    resource_action: {
        label: 'Resource action',
        hint: 'Act on something you already set up',
        icon: Wrench,
        ports: ['next', 'error'],
    },
};

/** The stored things a resource step can act on, and what it does to each. */
export const RESOURCE_META: Record<
    ResourceKind,
    {
        label: string;
        action: string;
        hint: string;
        icon: LucideIcon;
        picked: boolean;
    }
> = {
    certificate: {
        label: 'Certificate',
        action: 'Renew',
        hint: 'Issue a fresh certificate and install it',
        icon: ShieldCheck,
        picked: true,
    },
    dns_zone: {
        label: 'DNS zone',
        action: 'Sync records',
        hint: 'Pull the zone’s records from its provider',
        icon: Globe2,
        picked: true,
    },
    service: {
        label: 'Service',
        action: 'Roll back',
        hint: 'Go back to the previous successful deployment',
        icon: Rocket,
        picked: true,
    },
    panel_backup: {
        label: 'Panel backup',
        action: 'Run',
        hint: 'Back up the panel itself',
        icon: DatabaseBackup,
        picked: false,
    },
};

export function defaultTarget(resource: ResourceKind): ResourceTarget {
    switch (resource) {
        case 'certificate':
            return { resource, id: 0, action: 'renew' };
        case 'dns_zone':
            return { resource, id: 0, action: 'sync_records' };
        case 'service':
            return { resource, id: 0, action: 'rollback' };
        case 'panel_backup':
            return { resource, action: 'run' };
    }
}

export const ADDABLE_KINDS: NodeKind[] = [
    'run_command',
    'deploy_service',
    'http_request',
    'condition',
    'delay',
    'notify',
    'service_control',
    'backup_service',
    'swarm_scale',
    'run_workflow',
    'resource_action',
];

export type NodeCategory = 'trigger' | 'infrastructure' | 'logic' | 'integration';

export const CATEGORY_LABEL: Record<NodeCategory, string> = {
    trigger: 'Trigger',
    infrastructure: 'Infrastructure',
    logic: 'Flow & logic',
    integration: 'Integrations',
};

export const NODE_CATEGORY: Record<NodeKind, NodeCategory> = {
    trigger: 'trigger',
    run_command: 'infrastructure',
    deploy_service: 'infrastructure',
    service_control: 'infrastructure',
    backup_service: 'infrastructure',
    swarm_scale: 'infrastructure',
    condition: 'logic',
    delay: 'logic',
    run_workflow: 'logic',
    resource_action: 'infrastructure',
    http_request: 'integration',
    notify: 'integration',
};

export const PORT_LABEL: Record<Port, string> = {
    next: 'Next',
    true: 'True',
    false: 'False',
    error: 'On error',
};

export function defaultConfig(kind: NodeKind): NodeConfig {
    switch (kind) {
        case 'trigger':
            return { kind };
        case 'run_command':
            return { kind, server_id: null, command: '', timeout_secs: 300 };
        case 'deploy_service':
            return { kind, service_id: 0 };
        case 'http_request':
            return { kind, method: 'get', url: '', headers: {}, body: null };
        case 'condition':
            return {
                kind,
                left: '',
                operator: 'non_empty',
                right: '',
            };
        case 'delay':
            return { kind, amount: 1, unit: 'minutes' };
        case 'notify':
            return { kind, channel_id: null, title: '', message: '' };
        case 'service_control':
            return { kind, service_id: 0, action: 'restart' };
        case 'backup_service':
            return { kind, service_id: 0 };
        case 'swarm_scale':
            return { kind, service_id: 0, replicas: 1 };
        case 'run_workflow':
            return { kind, workflow_id: 0 };
        case 'resource_action':
            return { kind, target: defaultTarget('certificate') };
    }
}

export function defaultTrigger(kind: TriggerKind): WorkflowTrigger {
    switch (kind) {
        case 'schedule':
            return { kind, cron: '0 0 * * *', timezone: null };
        case 'deploy_finished':
            return { kind, outcome: 'any' };
        case 'git_push':
            return { kind, branch: null };
        case 'server_offline':
            return { kind, server_id: null };
        case 'manual':
        case 'webhook':
        case 'service_down':
        case 'backup_failed':
            return { kind };
    }
}

export const TRIGGER_META: Record<TriggerKind, { label: string; detail: string }> = {
    manual: { label: 'Manual', detail: 'Run it yourself from the panel' },
    schedule: { label: 'Schedule', detail: 'Run on a cron schedule' },
    webhook: { label: 'Webhook', detail: 'Run when a URL is called' },
    deploy_finished: {
        label: 'Deploy finished',
        detail: 'When a deployment succeeds or fails',
    },
    git_push: {
        label: 'Git push',
        detail: 'When a tracked repository is pushed to',
    },
    service_down: {
        label: 'Service down',
        detail: 'When a failed deployment leaves a service down',
    },
    backup_failed: {
        label: 'Backup failed',
        detail: 'When a service backup fails',
    },
    server_offline: {
        label: 'Server offline',
        detail: 'When a server stops reporting',
    },
};

export const TRIGGER_KINDS = Object.keys(TRIGGER_META) as TriggerKind[];

/** The `{{trigger.*}}` fields a trigger gives its nodes. */
export const TRIGGER_FIELDS: Partial<Record<TriggerKind, string[]>> = {
    deploy_finished: ['status', 'summary', 'service_id', 'deployment_id'],
    git_push: ['branch', 'commit', 'service_id'],
    service_down: ['reason', 'service_id'],
    backup_failed: ['output', 'service_id', 'backup_id'],
    server_offline: ['reason', 'server_id'],
};

/** What a node shows under its title. */
export function summarize(
    config: NodeConfig,
    options: {
        servers: PickerOption[];
        services: PickerOption[];
        workflows: PickerOption[];
        channels: PickerOption[];
        certificates: PickerOption[];
        dnsZones: PickerOption[];
    },
): string {
    const service = (id: number) => options.services.find((s) => s.id === id)?.name ?? 'Choose a service';
    switch (config.kind) {
        case 'trigger':
            return 'Starts the workflow';
        case 'run_command': {
            const first = config.command.trim().split('\n')[0];
            return first ? `$ ${first}` : NODE_META.run_command.hint;
        }
        case 'deploy_service':
            return options.services.find((s) => s.id === config.service_id)?.name ?? 'Choose a service';
        case 'http_request':
            return config.url ? `${config.method.toUpperCase()} ${config.url}` : NODE_META.http_request.hint;
        case 'condition':
            return config.left ? describeCondition(config) : NODE_META.condition.hint;
        case 'delay':
            return `Wait ${config.amount} ${config.unit}`;
        case 'notify':
            return options.channels.find((c) => c.id === config.channel_id)?.name ?? NODE_META.notify.hint;
        case 'service_control':
            return `${config.action[0].toUpperCase()}${config.action.slice(1)} · ${service(config.service_id)}`;
        case 'backup_service': {
            const target = options.services.find((s) => s.id === config.service_id)?.backup;
            return target ? `${service(config.service_id)} → ${target.destination}` : service(config.service_id);
        }
        case 'swarm_scale':
            return `${service(config.service_id)} → ${config.replicas}`;
        case 'run_workflow':
            return options.workflows.find((w) => w.id === config.workflow_id)?.name ?? 'Choose a workflow';
        case 'resource_action': {
            const { target } = config;
            const meta = RESOURCE_META[target.resource];
            if (target.resource === 'panel_backup') return `${meta.action} · ${meta.label}`;
            const pool = {
                certificate: options.certificates,
                dns_zone: options.dnsZones,
                service: options.services,
            }[target.resource];
            const name = pool.find((option) => option.id === target.id)?.name;
            return `${meta.action} · ${name ?? `choose a ${meta.label.toLowerCase()}`}`;
        }
    }
}

export function webhookUrl(hash: string | null): string | null {
    return hash ? `${window.location.origin}/webhooks/workflows/${hash}` : null;
}

/** Which preconfigured resource a node points at, so its card can show that resource's own logo. */
export type NodeVisual = {
    service?: ServiceIconSource;
    channel?: string;
    destination?: string;
    git?: boolean;
    icon?: LucideIcon;
};

export function visualOf(
    config: NodeConfig,
    options: { services: PickerOption[]; channels: PickerOption[] },
): NodeVisual | undefined {
    switch (config.kind) {
        case 'backup_service': {
            const option = options.services.find((s) => s.id === config.service_id);
            if (option?.backup) return { destination: option.backup.provider };
            return option?.icon ? { service: option.icon } : undefined;
        }
        case 'deploy_service':
        case 'service_control':
        case 'swarm_scale': {
            const icon = options.services.find((s) => s.id === config.service_id)?.icon;
            return icon ? { service: icon } : undefined;
        }
        case 'resource_action': {
            const { target } = config;
            if (target.resource === 'service') {
                const icon = options.services.find((s) => s.id === target.id)?.icon;
                if (icon) return { service: icon };
            }
            return { icon: RESOURCE_META[target.resource].icon };
        }
        case 'notify': {
            const kind = options.channels.find((c) => c.id === config.channel_id)?.detail;
            return kind ? { channel: kind } : undefined;
        }
        default:
            return undefined;
    }
}

export type StepField = 'status' | 'output' | 'exit_code';

/** What a condition looks at: a finished step's result, a field the trigger passed in, or any template. */
export type ConditionSubject =
    | { mode: 'step'; id: string; field: StepField }
    | { mode: 'trigger'; field: string }
    | { mode: 'custom' };

export const STEP_FIELD_LABEL: Record<StepField, string> = {
    status: 'Result',
    output: 'Output',
    exit_code: 'Exit code',
};

export function parseSubject(left: string): ConditionSubject {
    const step = /^\{\{\s*steps\.([\w-]+)\.(status|output|exit_code)\s*\}\}$/.exec(left.trim());
    if (step) return { mode: 'step', id: step[1], field: step[2] as StepField };
    const trigger = /^\{\{\s*trigger\.([\w.-]*)\s*\}\}$/.exec(left.trim());
    if (trigger) return { mode: 'trigger', field: trigger[1] };
    return { mode: 'custom' };
}

export const stepLeft = (id: string, field: StepField) => `{{steps.${id}.${field}}}`;
export const triggerLeft = (field: string) => `{{trigger.${field}}}`;

export const STEP_STATUS_VALUES: { value: string; label: string }[] = [
    { value: 'succeeded', label: 'Succeeded' },
    { value: 'failed', label: 'Failed' },
    { value: 'skipped', label: 'Skipped' },
];

export const CONDITION_OPERATORS: Record<ConditionOperator, { label: string; phrase: string; needsRight: boolean }> = {
    equals: { label: 'Equals', phrase: 'is', needsRight: true },
    not_equals: { label: 'Does not equal', phrase: 'is not', needsRight: true },
    contains: { label: 'Contains', phrase: 'contains', needsRight: true },
    starts_with: { label: 'Starts with', phrase: 'starts with', needsRight: true },
    ends_with: { label: 'Ends with', phrase: 'ends with', needsRight: true },
    greater_than: { label: 'Is greater than', phrase: '>', needsRight: true },
    less_than: { label: 'Is less than', phrase: '<', needsRight: true },
    non_empty: { label: 'Is not empty', phrase: 'is not empty', needsRight: false },
    empty: { label: 'Is empty', phrase: 'is empty', needsRight: false },
    exit_code_zero: { label: 'Exit code is 0', phrase: 'is 0', needsRight: false },
};

/** Operators that make sense for what is being checked. */
export function operatorsFor(subject: ConditionSubject): ConditionOperator[] {
    if (subject.mode === 'step' && subject.field === 'status') return ['equals', 'not_equals'];
    if (subject.mode === 'step' && subject.field === 'exit_code')
        return ['exit_code_zero', 'equals', 'not_equals', 'greater_than', 'less_than'];
    return [
        'contains',
        'equals',
        'not_equals',
        'starts_with',
        'ends_with',
        'non_empty',
        'empty',
        'greater_than',
        'less_than',
    ];
}

/** A condition in plain words, e.g. `run_command_2 output contains "ERROR"`. */
export function describeCondition(config: Extract<NodeConfig, { kind: 'condition' }>): string {
    const subject = parseSubject(config.left);
    const what =
        subject.mode === 'step'
            ? `${subject.id} ${STEP_FIELD_LABEL[subject.field].toLowerCase()}`
            : subject.mode === 'trigger'
              ? `trigger ${subject.field}`
              : config.left;
    const operator = CONDITION_OPERATORS[config.operator];
    return `${what} ${operator.phrase}${operator.needsRight ? ` "${config.right}"` : ''}`;
}
