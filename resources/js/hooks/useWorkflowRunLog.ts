import { useState } from 'react';
import { isRunActive, type WorkflowRun } from '../components/workflows/types';
import { useRunLogPush } from './useRunLogPush';
import { useTailLog } from './useTailLog';

/** A run's output, read from its end and kept current while the run is active. */
export function useWorkflowRunLog(run: WorkflowRun | undefined) {
    const id = run?.id;
    const active = !!run && isRunActive(run.status);
    const [grown, setGrown] = useState(0);
    useRunLogPush('workflow', active ? id : undefined, () => setGrown((count) => count + 1));
    const signature = run ? `${run.status}:${run.steps.map((step) => step.status).join()}:${grown}` : '';

    return useTailLog(id === undefined ? null : `/workflow-runs/${id}/log`, active, signature);
}
