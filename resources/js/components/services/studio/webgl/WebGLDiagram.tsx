import { List, Maximize, Minus, Plus, TriangleAlert } from 'lucide-react';
import { memo, type RefObject, useCallback, useEffect, useImperativeHandle, useMemo, useRef, useState } from 'react';
import type { DiagramTable, SchemaGraph } from '../../../../lib/studioDiagram';
import { cn } from '../../../../lib/utils';
import { Button } from '../../../ui/button';
import type { HighlightStore } from '../diagramHighlight';
import { createJob } from '../diagramJobs';
import type { DiagramPrefs, Rect } from '../diagramLayout';
import { arrangement, DIAGRAM_COLORS, type Positions, store as save, stored } from '../diagramPlaces';
import { RelationDetails } from '../RelationDetails';
import type { Camera } from './camera';
import { TableInspector, TableList } from './Inspector';
import { applyRoutes, createStore, type Store } from './store';
import { readTheme } from './theme';
import { createView, type View } from './view';

/** Past this many tables, routing lines around cards takes too long, and they stay plain elbows. */
const ROUTE_UP_TO = 500;

export interface DiagramHandle {
    focus(ids: string[]): void;
    rects(): Map<string, Rect>;
}

interface Props {
    handle: RefObject<DiagramHandle | null>;
    graph: SchemaGraph;
    prefs: DiagramPrefs;
    positionsKey: string | null;
    arranged: number;
    expanded: boolean;
    viewport: RefObject<Camera | null>;
    highlight: HighlightStore;
    onSelect: (id: string | null) => void;
    onOpen: (table: DiagramTable, view: 'data' | 'structure') => void;
}

const rectsOf = (store: Store) =>
    new Map<string, Rect>(
        store.ids.map((id, i) => [id, { x: store.X[i], y: store.Y[i], width: store.W[i], height: store.H[i] }]),
    );

export const WebGLDiagram = memo(function WebGLDiagram({
    handle,
    graph,
    prefs,
    positionsKey,
    arranged,
    expanded,
    viewport,
    highlight,
    onSelect,
    onOpen,
}: Props) {
    const container = useRef<HTMLDivElement>(null);
    const host = useRef<HTMLDivElement>(null);
    const view = useRef<View | null>(null);
    const current = useRef<Store | null>(null);
    /** Asked for before the layout came back. */
    const wanted = useRef<string[] | null>(null);
    const lastArranged = useRef(arranged);
    const [layoutJob] = useState(() => createJob());
    const [routeJob] = useState(() => createJob());
    const [picked, setPicked] = useState<{ id: string; kind: 'table' | 'relation' } | null>(null);
    const [listed, setListed] = useState(false);
    const [software, setSoftware] = useState(false);
    const [ready, setReady] = useState(false);

    const { layout, columns, types, keys, indexes, nullability } = prefs;
    const shape = useMemo<DiagramPrefs>(
        () => ({ layout, columns, types, keys, indexes, nullability, hideUnrelated: false, minimap: false }),
        [layout, columns, types, keys, indexes, nullability],
    );

    const dismiss = useCallback(() => {
        setPicked(null);
        onSelect(null);
    }, [onSelect]);
    const goTo = useCallback(
        (id: string) => {
            setPicked({ id, kind: 'table' });
            onSelect(id);
            view.current?.focus([id]);
        },
        [onSelect],
    );

    const route = useCallback(
        (store: Store) => {
            if (store.n > ROUTE_UP_TO) return;
            const rects = rectsOf(store);
            routeJob.run({ kind: 'routes', graph: store.graph, rects, prefs: shape }, ({ routes }) => {
                const stale = new Set<number>();
                store.ids.forEach((id, i) => {
                    const rect = rects.get(id)!;
                    if (Math.fround(rect.x) !== store.X[i] || Math.fround(rect.y) !== store.Y[i]) stale.add(i);
                });
                applyRoutes(store, routes, stale);
                view.current?.redraw();
            });
        },
        [routeJob, shape],
    );

    // The callbacks a view keeps must see the latest props.
    const latest = useRef({ onSelect, onOpen, positionsKey, shape, route });
    useEffect(() => {
        latest.current = { onSelect, onOpen, positionsKey, shape, route };
    });

    useEffect(() => {
        const slot = arrangement(shape);
        const positions: Positions = positionsKey === null ? {} : stored<Positions>(positionsKey);
        if (lastArranged.current !== arranged) {
            lastArranged.current = arranged;
            delete positions[slot];
            if (positionsKey !== null) save(positionsKey, positions);
        }
        let watcher: MutationObserver | null = null;
        let pending = 0;
        layoutJob.run({ kind: 'layout', graph, prefs: shape }, (rects) => {
            for (const [id, place] of Object.entries(positions[slot] ?? {})) {
                const rect = rects.get(id);
                if (rect) rects.set(id, { ...rect, ...place });
            }
            const store = createStore(graph, rects, shape);
            let theme = readTheme(container.current!);
            const made = createView(host.current!, store, theme, highlight, {
                select(id, kind) {
                    setPicked(id ? { id, kind } : null);
                    latest.current.onSelect(id);
                },
                open(id) {
                    const table = store.tables[store.index.get(id)!];
                    if (!table.external) latest.current.onOpen(table, 'data');
                },
                dropped(id, x, y) {
                    const key = latest.current.positionsKey;
                    if (key !== null) {
                        const saved = stored<Positions>(key);
                        const at = arrangement(latest.current.shape);
                        saved[at] = { ...saved[at], [id]: { x, y } };
                        save(key, saved);
                    }
                    latest.current.route(store);
                },
                camera(camera) {
                    viewport.current = camera;
                },
                renderer(kind) {
                    setSoftware(kind === 'canvas2d');
                },
            });
            view.current = made;
            current.current = store;
            made.open(viewport.current);
            if (wanted.current) made.focus(wanted.current, false);
            wanted.current = null;
            setReady(true);
            latest.current.route(store);
            // The theme is a class and attributes on the page's root; colours are read again when they change.
            watcher = new MutationObserver(() => {
                cancelAnimationFrame(pending);
                pending = requestAnimationFrame(() => {
                    const next = readTheme(container.current!);
                    if (JSON.stringify(next) === JSON.stringify(theme)) return;
                    theme = next;
                    made.retheme(next);
                });
            });
            watcher.observe(document.documentElement, { attributes: true });
        });
        return () => {
            layoutJob.stop();
            routeJob.stop();
            watcher?.disconnect();
            cancelAnimationFrame(pending);
            if (view.current) viewport.current = view.current.camera();
            view.current?.dispose();
            view.current = null;
            current.current = null;
        };
    }, [graph, shape, arranged, positionsKey, highlight, viewport, layoutJob, routeJob]);

    useImperativeHandle(
        handle,
        () => ({
            focus(ids) {
                if (view.current) view.current.focus(ids);
                else wanted.current = ids;
            },
            rects: () => (current.current ? rectsOf(current.current) : new Map()),
        }),
        [],
    );

    const wasExpanded = useRef(expanded);
    useEffect(() => {
        if (wasExpanded.current === expanded) return;
        wasExpanded.current = expanded;
        const timer = window.setTimeout(() => view.current?.fit(), 80);
        return () => window.clearTimeout(timer);
    }, [expanded]);

    const table = picked?.kind === 'table' ? graph.tables.find((entry) => entry.id === picked.id) : undefined;
    const relation = picked?.kind === 'relation' ? graph.relations.find((entry) => entry.id === picked.id) : undefined;
    const tool = (label: string, Icon: typeof Plus, act: () => void, pressed?: boolean) => (
        <Button
            variant="ghost"
            size="icon-sm"
            className={cn('text-muted-foreground [&_svg]:size-3.5', pressed && 'bg-accent text-foreground')}
            aria-label={label}
            aria-pressed={pressed}
            title={label}
            onClick={act}
        >
            <Icon />
        </Button>
    );

    return (
        <div
            ref={container}
            data-lod="near"
            className={cn('erd-canvas relative size-full bg-(--erd-canvas)', DIAGRAM_COLORS)}
            onKeyDown={(event) => {
                if (event.key !== 'Escape') return;
                if (listed) setListed(false);
                else dismiss();
            }}
        >
            <div
                ref={host}
                data-diagram-view
                tabIndex={0}
                role="application"
                aria-label="Schema diagram. Arrow keys pan, plus and minus zoom, zero fits. Use the table list to pick a table."
                className="absolute inset-0 cursor-grab touch-none overflow-hidden outline-none focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset"
            />
            <p role="status" className="sr-only">
                {table ? `${table.name} selected, ${table.columns.length} columns` : ''}
            </p>
            {!ready && (
                <p role="status" className="absolute inset-x-0 top-4 text-center text-xs text-muted-foreground">
                    Arranging {graph.tables.length} tables…
                </p>
            )}
            {software && (
                <p className="pointer-events-none absolute top-2 left-1/2 flex -translate-x-1/2 items-center gap-1.5 rounded-md border border-border bg-popover px-2 py-1 text-xs whitespace-nowrap text-muted-foreground shadow-sm">
                    <TriangleAlert className="size-3.5 text-warning" />
                    Hardware acceleration is off, so drawing may be slower.
                </p>
            )}
            <div className="absolute top-2 left-2 z-10 rounded-lg border border-border bg-card">
                {tool('Table list', List, () => setListed((open) => !open), listed)}
            </div>
            {listed && <TableList tables={graph.tables} onGo={goTo} />}
            <div className="absolute bottom-3 left-3 z-10 flex flex-col rounded-lg border border-border bg-card">
                {tool('Zoom in', Plus, () => view.current?.zoomBy(1.25))}
                {tool('Zoom out', Minus, () => view.current?.zoomBy(0.8))}
                {tool('Fit view', Maximize, () => view.current?.fit())}
            </div>
            {table && <TableInspector graph={graph} table={table} onGo={goTo} onOpen={onOpen} onClose={dismiss} />}
            {relation && (
                <div className="absolute top-2 left-1/2 z-10 w-max max-w-[calc(100%-1rem)] -translate-x-1/2">
                    <RelationDetails graph={graph} relation={relation} onGo={goTo} onClose={dismiss} />
                </div>
            )}
        </div>
    );
});
