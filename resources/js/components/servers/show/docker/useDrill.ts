import { useCallback, useEffect, useState } from 'react';
import type { DockerView } from './types';

interface Drill {
    view: DockerView;
    id: string;
}

/** `#docker/volumes/<id>`, `#docker/swarm/<id>` or `#docker/containers/<id>/files`. */
function readHash(): Drill | null {
    const [section, view, id] = window.location.hash.slice(1).split('/');
    if (section !== 'docker' || !id || (view !== 'volumes' && view !== 'containers' && view !== 'swarm')) return null;
    return { view, id: decodeURIComponent(id) };
}

const listHash = (view: DockerView) => `#docker/${view}`;
const drillHash = ({ view, id }: Drill) =>
    `${listHash(view)}/${encodeURIComponent(id)}${view === 'containers' ? '/files' : ''}`;

/** Which item is shown in place of its list. It lives in the address, so Back returns to the list. */
export function useDrill(view: DockerView, active: boolean) {
    const [drill, setDrill] = useState(readHash);
    const drilled = drill?.view === view ? drill.id : null;
    if (drill && drill.view !== view) setDrill(null);

    // Inertia answers Back by rebuilding the page, which reads the address again. This covers the rest.
    useEffect(() => {
        const onPop = () => setDrill(readHash());
        window.addEventListener('popstate', onPop);
        return () => window.removeEventListener('popstate', onPop);
    }, []);

    // The sidebar writes the list's address when it brings the tab back.
    useEffect(() => {
        if (active && drill) window.history.replaceState(window.history.state, '', drillHash(drill));
    }, [active, drill]);

    const open = useCallback(
        (id: string) => {
            const next = { view, id };
            window.history.pushState(window.history.state, '', drillHash(next));
            setDrill(next);
        },
        [view],
    );
    // Rewrites the entry rather than going back to the list's, so the list stays as it was left.
    const back = useCallback(() => {
        window.history.replaceState(window.history.state, '', listHash(view));
        setDrill(null);
    }, [view]);

    useEffect(() => {
        if (!active || drilled === null) return;
        const onKey = (event: KeyboardEvent) => {
            if (event.key !== 'Escape') return;
            // Whatever is open above the list of files takes Escape first.
            const above =
                '[role="menu"], [role="dialog"], [role="alertdialog"], [role="listbox"], [data-testid="file-manager"].fixed';
            if (document.querySelector(above)) return;
            if (event.target instanceof HTMLInputElement && event.target.value !== '') return;
            back();
        };
        // Capture, so it looks before anything above has closed itself.
        window.addEventListener('keydown', onKey, true);
        return () => window.removeEventListener('keydown', onKey, true);
    }, [active, drilled, back]);

    return { drilled, open, back };
}
