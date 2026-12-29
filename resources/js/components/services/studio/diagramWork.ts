/** The diagram's heavy geometry, as messages: run in a worker so the page never waits on it. */
import type { SchemaGraph } from '../../../lib/studioDiagram';
import { type DiagramPrefs, layoutTables, type Rect, relationRoutes, trunks } from './diagramLayout';

export type Work =
    | { kind: 'layout'; graph: SchemaGraph; prefs: DiagramPrefs }
    | { kind: 'routes'; graph: SchemaGraph; rects: Map<string, Rect>; prefs: DiagramPrefs };

export type Done<W extends Work> = W extends { kind: 'layout' }
    ? Map<string, Rect>
    : { routes: ReturnType<typeof relationRoutes>; trunks: ReturnType<typeof trunks> };

export function perform<W extends Work>(work: W): Done<W> {
    const job: Work = work;
    if (job.kind === 'layout') return layoutTables(job.graph, job.prefs) as Done<W>;
    const routes = relationRoutes(job.graph, job.rects, job.prefs);
    return { routes, trunks: trunks(routes) } as Done<W>;
}
