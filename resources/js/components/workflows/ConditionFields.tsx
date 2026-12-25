import { Braces, ListChecks, Zap } from 'lucide-react';
import { useState } from 'react';
import { SHEET_INPUT_CLS, SheetField } from '../shared/SheetFields';
import { SearchSelect } from '../ui/search-select';
import {
    CONDITION_OPERATORS,
    type ConditionOperator,
    type ConditionSubject,
    describeCondition,
    type NodeConfig,
    operatorsFor,
    parseSubject,
    STEP_FIELD_LABEL,
    STEP_STATUS_VALUES,
    type StepField,
    stepLeft,
    TRIGGER_FIELDS,
    triggerLeft,
    type WorkflowTrigger,
} from './types';

type Condition = Extract<NodeConfig, { kind: 'condition' }>;
type Mode = ConditionSubject['mode'];

const MODES: { value: Mode; label: string; detail: string; icon: React.ReactNode }[] = [
    {
        value: 'step',
        label: 'Result of an earlier step',
        detail: 'Its output, exit code or whether it succeeded',
        icon: <ListChecks className="size-4 text-muted-foreground" />,
    },
    {
        value: 'trigger',
        label: 'Data from the trigger',
        detail: 'A field the trigger passed in, like the branch',
        icon: <Zap className="size-4 text-muted-foreground" />,
    },
    {
        value: 'custom',
        label: 'Custom value',
        detail: 'Any text with {{…}} placeholders',
        icon: <Braces className="size-4 text-muted-foreground" />,
    },
];

const STATUS_DOT: Record<string, string> = {
    succeeded: 'bg-emerald-500',
    failed: 'bg-rose-500',
    skipped: 'bg-muted-foreground/50',
};

const StatusDot = ({ value }: { value: string }) => (
    <span className="flex size-4 items-center justify-center">
        <span className={`size-2 rounded-full ${STATUS_DOT[value] ?? 'bg-muted-foreground/50'}`} />
    </span>
);

const FIELD_OPTIONS = (Object.keys(STEP_FIELD_LABEL) as StepField[]).map((field) => ({
    value: field,
    label: STEP_FIELD_LABEL[field],
    detail: {
        status: 'Succeeded, failed or skipped',
        output: 'What the step printed',
        exit_code: 'Number it exited with',
    }[field],
}));

/** The question a Condition asks: what to look at, how to compare it and what to compare it with. */
export function ConditionFields({
    config,
    steps,
    trigger,
    onChange,
}: {
    config: Condition;
    steps: { id: string; label: string }[];
    trigger: WorkflowTrigger;
    onChange: (config: NodeConfig) => void;
}) {
    const subject = parseSubject(config.left);
    // What the user chose wins; until then the text decides, and a blank one starts on the step before it.
    const [picked, setPicked] = useState<Mode | null>(null);
    const derived: Mode = subject.mode === 'custom' && !config.left.trim() && steps.length > 0 ? 'step' : subject.mode;
    const mode = picked ?? derived;
    const effective: ConditionSubject =
        mode === 'step'
            ? subject.mode === 'step'
                ? subject
                : { mode: 'step', id: '', field: 'output' }
            : mode === 'trigger'
              ? subject.mode === 'trigger'
                  ? subject
                  : { mode: 'trigger', field: '' }
              : { mode: 'custom' };
    const operators = operatorsFor(effective);
    const operator = operators.includes(config.operator) ? config.operator : operators[0];
    const needsRight = CONDITION_OPERATORS[operator].needsRight;
    const isStatus = effective.mode === 'step' && effective.field === 'status';
    const triggerFields = TRIGGER_FIELDS[trigger.kind] ?? [];

    const apply = (left: string, next: ConditionSubject) => {
        const allowed = operatorsFor(next);
        const wasStatus = effective.mode === 'step' && effective.field === 'status';
        const nowStatus = next.mode === 'step' && next.field === 'status';
        onChange({
            ...config,
            left,
            operator: allowed.includes(config.operator) ? config.operator : allowed[0],
            right: nowStatus && !wasStatus ? 'failed' : !nowStatus && wasStatus ? '' : config.right,
        });
    };
    const setStep = (id: string, field: StepField) => apply(stepLeft(id, field), { mode: 'step', id, field });
    const setTriggerField = (field: string) => apply(triggerLeft(field), { mode: 'trigger', field });

    const setMode = (next: Mode) => {
        if (next === mode) return;
        setPicked(next);
        if (next === 'step') {
            const id = steps[steps.length - 1]?.id ?? '';
            if (id) setStep(id, 'output');
            else onChange({ ...config, left: '' });
        } else if (next === 'trigger') setTriggerField(triggerFields[0] ?? '');
        else onChange({ ...config, operator: 'contains' });
    };

    const stepId = effective.mode === 'step' ? effective.id : '';
    const stepField = effective.mode === 'step' ? effective.field : 'output';
    const summary = config.left.trim() ? describeCondition({ ...config, operator }) : null;

    return (
        <>
            <SheetField label="Check" hint="Pick what the True / False decision is based on.">
                <SearchSelect
                    className="h-9"
                    aria-label="What to check"
                    searchable={false}
                    value={mode}
                    options={MODES}
                    onValueChange={(value) => setMode(value as Mode)}
                />
            </SheetField>

            {mode === 'step' && (
                <div className="grid grid-cols-2 gap-3">
                    <SheetField label="Step">
                        <SearchSelect
                            className="h-9"
                            aria-label="Step"
                            placeholder={steps.length ? 'Choose a step' : 'No other steps yet'}
                            value={stepId}
                            options={steps.map((step) => ({ value: step.id, label: step.label, detail: step.id }))}
                            onValueChange={(id) => setStep(id, stepField)}
                        />
                    </SheetField>
                    <SheetField label="Look at">
                        <SearchSelect
                            className="h-9"
                            aria-label="What to look at"
                            searchable={false}
                            value={stepField}
                            options={FIELD_OPTIONS}
                            onValueChange={(field) => setStep(stepId, field as StepField)}
                        />
                    </SheetField>
                </div>
            )}

            {mode === 'trigger' && (
                <SheetField
                    label="Trigger field"
                    hint={triggerFields.length ? undefined : 'Name of a field in the webhook body.'}
                >
                    {triggerFields.length ? (
                        <SearchSelect
                            className="h-9"
                            aria-label="Trigger field"
                            searchable={false}
                            value={subject.mode === 'trigger' ? subject.field : ''}
                            options={triggerFields.map((field) => ({ value: field, label: field }))}
                            onValueChange={setTriggerField}
                        />
                    ) : (
                        <input
                            value={subject.mode === 'trigger' ? subject.field : ''}
                            placeholder="e.g. branch"
                            className={`${SHEET_INPUT_CLS} font-mono text-xs`}
                            onChange={(event) => setTriggerField(event.target.value.trim())}
                        />
                    )}
                </SheetField>
            )}

            {mode === 'custom' && (
                <SheetField label="Value" hint="Use {{trigger.field}} or {{steps.<node id>.output}}.">
                    <input
                        value={config.left}
                        placeholder="{{steps.build.output}}"
                        className={`${SHEET_INPUT_CLS} font-mono text-xs`}
                        onChange={(event) => onChange({ ...config, left: event.target.value })}
                    />
                </SheetField>
            )}

            <SheetField label="Is true when it">
                <SearchSelect
                    className="h-9"
                    aria-label="Operator"
                    searchable={false}
                    value={operator}
                    options={operators.map((value) => ({ value, label: CONDITION_OPERATORS[value].label }))}
                    onValueChange={(value) => onChange({ ...config, operator: value as ConditionOperator })}
                />
            </SheetField>

            {needsRight &&
                (isStatus ? (
                    <SheetField label="Result">
                        <SearchSelect
                            className="h-9"
                            aria-label="Result to compare with"
                            searchable={false}
                            value={config.right}
                            options={STEP_STATUS_VALUES.map((status) => ({
                                ...status,
                                icon: <StatusDot value={status.value} />,
                            }))}
                            onValueChange={(right) => onChange({ ...config, right })}
                        />
                    </SheetField>
                ) : (
                    <SheetField
                        label={operator === 'greater_than' || operator === 'less_than' ? 'Number' : 'Compared with'}
                    >
                        <input
                            value={config.right}
                            placeholder={
                                stepField === 'exit_code' && mode === 'step'
                                    ? '0'
                                    : operator === 'contains'
                                      ? 'text to look for'
                                      : 'value'
                            }
                            className={`${SHEET_INPUT_CLS} font-mono text-xs`}
                            onChange={(event) => onChange({ ...config, right: event.target.value })}
                        />
                    </SheetField>
                ))}

            <div className="flex flex-col gap-2 rounded-lg border border-border bg-muted/40 px-3.5 py-3 text-[13px]">
                <p className="text-muted-foreground">
                    {summary ? (
                        <>
                            Goes <span className="font-medium text-emerald-600 dark:text-emerald-400">True</span> when{' '}
                            <span className="font-mono text-foreground">{summary}</span>
                        </>
                    ) : (
                        'Choose what to check and the rule below.'
                    )}
                </p>
                <p className="text-muted-foreground">
                    Otherwise it goes <span className="font-medium text-amber-600 dark:text-amber-400">False</span>.
                    Connect each one to the step that should run next. A branch with nothing connected just ends.
                </p>
            </div>
        </>
    );
}
