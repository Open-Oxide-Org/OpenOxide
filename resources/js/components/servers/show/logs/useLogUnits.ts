import { useHttp } from '@inertiajs/react';
import { useEffect, useRef, useState } from 'react';

/** The units with something in the journal, asked for once someone wants to pick one. */
export function useLogUnits(serverId: number, wanted: boolean): string[] {
    const http = useHttp<Record<string, never>, string[]>({});
    const request = useRef(http);
    request.current = http;
    const [units, setUnits] = useState<string[] | null>(null);
    const missing = wanted && units === null;

    useEffect(() => {
        if (!missing) return;
        // A failure shows where the logs themselves are read.
        void request.current.get(`/servers/${serverId}/log-units`, { onSuccess: setUnits }).catch(() => undefined);
    }, [serverId, missing]);

    return units ?? [];
}
