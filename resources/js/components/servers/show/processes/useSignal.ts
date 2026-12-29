import { useState } from 'react';
import { csrfToken } from '../../../../lib/csrfToken';
import { errorMessage } from '../../../../lib/errorMessage';
import { toast } from '../../../../lib/toast';
import { type ProcessEntry, type Signal, signalOrder, signalSummary } from './processes';

async function post(serverId: number, signal: Signal, { pid, name, start_id }: ProcessEntry) {
    const response = await fetch(`/servers/${serverId}/processes/${pid}/signal`, {
        method: 'POST',
        headers: { Accept: 'application/json', 'Content-Type': 'application/json', 'X-XSRF-TOKEN': csrfToken() },
        body: JSON.stringify({ signal, name, start_id }),
    }).catch(() => {
        throw new Error('The panel did not answer. Refresh to see what changed.');
    });
    if (!response.ok) throw new Error(errorMessage(await response.text()) ?? 'The signal was not sent.');
}

/** Signals processes one after another and says how many worked and failed. */
export function useSignal(serverId: number, onSettled: () => void) {
    const [running, setRunning] = useState(false);

    const send = async (signal: Signal, processes: ProcessEntry[]) => {
        setRunning(true);
        const sent: ProcessEntry[] = [];
        const failures: string[] = [];
        for (const process of signalOrder(processes)) {
            try {
                await post(serverId, signal, process);
                sent.push(process);
            } catch (failure) {
                failures.push((failure as Error).message);
            }
        }
        setRunning(false);
        const summary = signalSummary(signal, sent, failures);
        if (failures.length > 0) toast.error(summary);
        else toast.success(summary);
        onSettled();
    };

    return { send, running };
}
