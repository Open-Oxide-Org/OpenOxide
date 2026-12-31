import { isRunActive, type WorkflowRun } from '../components/workflows/types';
import { useTailLog } from './useTailLog';

/** A run's output, read from its end and kept current while the run is active. */
export function useWorkflowRunLog(run: WorkflowRun | undefined) {
    const id = run?.id;
    const active = !!run && isRunActive(run.status);
    const signature = run ? `${run.status}:${run.steps.map((step) => step.status).join()}` : '';

    return useTailLog(id === undefined ? null : `/workflow-runs/${id}/log`, active, signature);
}
