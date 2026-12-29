import { router, usePage } from '@inertiajs/react';
import { useEcho } from '@laravel/echo-react';
import { useEffect, useState, useContext } from 'react';
import { type WorkflowRun, type WorkflowRunEvent, isRunActive } from '../components/workflows/types';
import { echoEnabled } from '../lib/reverb';
import { DashboardRealtimeConnected } from './useDashboardRealtime';

/** Pushes every `workflow.run` broadcast of the signed-in user; render it only when Echo is configured. */
function WorkflowRealtime({ userId, onEvent }: { userId: number; onEvent: (event: WorkflowRunEvent) => void }) {
    useEcho<WorkflowRunEvent>(`user.${userId}`, '.workflow.run', onEvent);
    return null;
}

/**
 * The workflow's runs, kept live: broadcasts update a run's status and steps in place. Without
 * Reverb the page reloads its props while a run is active instead. Broadcasts reach only the
 * workflow's owner, so anyone else reloads too, also while idle to notice a new run.
 */
export function useWorkflowRuns(workflowId: number, ownerId: number, initial: WorkflowRun[]) {
    const userId = usePage<{ auth?: { user?: { id: number } | null } }>().props.auth?.user?.id;
    const [runs, setRuns] = useState(initial);

    useEffect(() => setRuns(initial), [initial]);

    const apply = (event: WorkflowRunEvent) => {
        if (event.workflow_id !== workflowId) return;
        setRuns((current) => {
            const known = current.some((run) => run.id === event.run_id);
            if (!known) {
                // A run started elsewhere (a schedule, a webhook); fetch its row.
                router.reload({ only: ['runs', 'workflow'] });
                return current;
            }
            return current.map((run) =>
                run.id === event.run_id
                    ? {
                          ...run,
                          status: event.run_status ?? event.status,
                          wake_at: event.wake_at,
                          started_at: event.started_at,
                          finished_at: event.finished_at,
                          steps: event.steps,
                      }
                    : run,
            );
        });
        if (!isRunActive(event.run_status ?? event.status)) router.reload({ only: ['workflow'] });
    };

    const active = runs.some((run) => isRunActive(run.status));
    const connected = useContext(DashboardRealtimeConnected);
    const live = connected && userId === ownerId;
    useEffect(() => {
        if (live) return;
        if (!active && userId === ownerId) return;
        const timer = window.setInterval(() => router.reload({ only: ['runs', 'workflow'] }), active ? 2000 : 10000);
        return () => window.clearInterval(timer);
    }, [active, live, userId, ownerId]);

    const realtime = echoEnabled && userId !== undefined ? <WorkflowRealtime userId={userId} onEvent={apply} /> : null;

    return { runs, realtime };
}
