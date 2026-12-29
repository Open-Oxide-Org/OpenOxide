import { useEffect, useRef, useState } from 'react';
import { loadSchemaGraph, type SchemaGraph, type SchemaProgress } from '../../../lib/studioDiagram';
import type { StudioEngine } from '../../../lib/studioCompletion';
import type { StudioRead } from '../../../lib/studioStructure';

const formatter = new Intl.NumberFormat('en-US');

export function schemaProgressLabel(progress: SchemaProgress | null) {
    if (!progress || progress.total === null) {
        return progress?.tables ? `Loading schema… ${formatter.format(progress.tables)} tables` : 'Reading the schema…';
    }
    return `Loading schema… ${formatter.format(progress.tables)} / ${formatter.format(progress.total)} tables`;
}

/** Loads the schema once the diagram is shown, and again whenever `wanted` changes. */
export function useSchemaGraph(engine: StudioEngine, read: StudioRead, visible: boolean, wanted: string) {
    const [graph, setGraph] = useState<SchemaGraph | null>(null);
    const [error, setError] = useState<string | null>(null);
    const [loading, setLoading] = useState(false);
    const [progress, setProgress] = useState<SchemaProgress | null>(null);
    /** The load the graph on screen came from. */
    const [current, setCurrent] = useState<string | null>(null);
    const loaded = useRef<string | null>(null);

    useEffect(() => {
        if (!visible || loaded.current === wanted) return;
        loaded.current = wanted;
        setLoading(true);
        setError(null);
        setProgress(null);
        const stale = () => loaded.current !== wanted;
        loadSchemaGraph(engine, read, {
            cancelled: stale,
            onProgress: (next) => {
                if (!stale()) setProgress(next);
            },
        }).then(
            (next) => {
                if (stale()) return;
                setGraph(next);
                setCurrent(wanted);
                setLoading(false);
            },
            (failure: unknown) => {
                if (stale()) return;
                setGraph(null);
                setError(failure instanceof Error ? failure.message : 'The schema could not be read.');
                setLoading(false);
            },
        );
    }, [visible, wanted, engine, read]);

    // A closed diagram asks for no more pages.
    useEffect(
        () => () => {
            loaded.current = null;
        },
        [],
    );

    return { graph, error, loading, progress, current };
}
