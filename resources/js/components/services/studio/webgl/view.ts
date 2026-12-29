/**
 * The canvas diagram without React: camera, pointer input, and a frame only when something changed.
 * It draws from the store, so a lost GPU context or a new theme is a new renderer over the same arrays.
 */
import { createCanvasRenderer } from './canvas2d';
import { type Camera, clampZoom, fitRect, zoomAt } from './camera';
import { createGlRenderer } from './gl';
import { tierOf } from './lod';
import type { Renderer, Scene } from './scene';
import { extent } from './spatial';
import { hitRelation, hitTable, moveTable, relationsOf, type Store } from './store';
import type { Theme } from './theme';
import type { HighlightStore } from '../diagramHighlight';

export interface ViewEvents {
    select(id: string | null, kind: 'table' | 'relation'): void;
    open(id: string): void;
    /** A table was dragged and let go. */
    dropped(id: string, x: number, y: number): void;
    camera(camera: Camera): void;
    /** Which renderer is drawing, and why not WebGL2 when it is not. */
    renderer(kind: Renderer['kind'], reason: string | null): void;
}

/** How long after the last movement the picture is redrawn sharp. */
const SETTLE_MS = 160;
const GLIDE_MS = 250;
/** How far a pressed pointer travels before it drags rather than clicks. */
const SLOP = 4;

export function createView(
    host: HTMLElement,
    store: Store,
    theme: Theme,
    highlight: HighlightStore,
    events: ViewEvents,
) {
    const scene: Scene = {
        store,
        theme,
        focus: new Set(),
        near: new Set(),
        wires: new Set(),
        dimTables: false,
        dimWires: false,
    };
    let camera: Camera = { x: 0, y: 0, zoom: 1 };
    let renderer: Renderer | null = null;
    let canvas: HTMLCanvasElement;
    let frame = 0;
    let frames = 0;
    let settled = true;
    let settling: number | undefined;
    let glide: { from: Camera; to: Camera; began: number } | null = null;
    let disposed = false;

    /** What the pointer is over; told to the store only when it changes, as the store waits for it to rest. */
    let over: string | null = null;
    const hover = (id: string | null) => {
        // While the store is held it ignores hovers, so none is counted as told.
        if (!settled || id === over) return;
        over = id;
        highlight.hover(id);
    };
    const hold = (held: boolean) => {
        // Holding drops a hover still waiting, so it is told again afterwards.
        if (held) over = null;
        highlight.hold(held);
    };

    const invalidate = () => {
        if (!frame && !disposed) frame = requestAnimationFrame(render);
    };

    function render(now: number) {
        frame = 0;
        if (glide) {
            const t = Math.min(1, Math.max(0, (now - glide.began) / GLIDE_MS));
            const eased = 1 - (1 - t) ** 3;
            const { from, to } = glide;
            camera = {
                x: from.x + (to.x - from.x) * eased,
                y: from.y + (to.y - from.y) * eased,
                zoom: from.zoom + (to.zoom - from.zoom) * eased,
            };
            if (t === 1) glide = null;
            else invalidate();
            moving();
        }
        if (!renderer || !canvas.width || !canvas.height) return;
        const owed = renderer.draw(scene, camera, window.devicePixelRatio || 1, settled && !glide);
        // Read by tests: proof that an idle diagram draws nothing.
        host.dataset.frames = String(++frames);
        host.dataset.zoom = camera.zoom.toFixed(3);
        host.dataset.tier = String(tierOf(camera.zoom));
        if (owed) invalidate();
    }

    /** The view is on the move: hover waits, and sharp text comes once it rests. */
    function moving() {
        settled = false;
        hold(true);
        window.clearTimeout(settling);
        settling = window.setTimeout(() => {
            settled = true;
            hold(false);
            events.camera(camera);
            invalidate();
        }, SETTLE_MS);
    }

    function look(next: Camera) {
        glide = null;
        camera = next;
        moving();
        invalidate();
    }

    // --- renderer, its canvas, and what happens when the GPU goes away --------------------------------------------
    const lost = (event: Event) => {
        event.preventDefault();
        renderer = null;
    };
    const restored = () => start(false);

    function resize() {
        const dpr = window.devicePixelRatio || 1;
        const width = Math.round(host.clientWidth * dpr);
        const height = Math.round(host.clientHeight * dpr);
        if (canvas.width !== width || canvas.height !== height) {
            canvas.width = width;
            canvas.height = height;
            invalidate();
        }
    }

    function freshCanvas() {
        canvas?.removeEventListener('webglcontextlost', lost);
        canvas?.removeEventListener('webglcontextrestored', restored);
        canvas?.remove();
        canvas = document.createElement('canvas');
        canvas.className = 'absolute inset-0 size-full';
        canvas.setAttribute('aria-hidden', 'true');
        canvas.addEventListener('webglcontextlost', lost);
        canvas.addEventListener('webglcontextrestored', restored);
        host.append(canvas);
        resize();
    }

    /** `fresh` takes a new canvas; a restored context keeps the one it was lost on. */
    function start(fresh: boolean) {
        let reason: string | null = null;
        if (fresh) freshCanvas();
        try {
            renderer = createGlRenderer(canvas, scene);
        } catch (error) {
            reason = error instanceof Error ? error.message : 'WebGL2 failed';
            // A canvas keeps the kind of its first context.
            freshCanvas();
            renderer = createCanvasRenderer(canvas);
        }
        host.dataset.renderer = renderer.kind;
        events.renderer(renderer.kind, reason);
        invalidate();
    }

    // --- emphasis, from the same store the React Flow canvas uses ---------------------------------------------------
    function emphasise() {
        const focusing = highlight.focusing();
        const focus = new Set<number>();
        const near = new Set<number>();
        const wires = new Set<number>();
        store.ids.forEach((id, i) => {
            const found = highlight.of(id);
            if (found) (found === 'focus' ? focus : near).add(i);
        });
        store.relationIds.forEach((id, e) => {
            if (highlight.of(id)) wires.add(e);
        });
        Object.assign(scene, { focus, near, wires, dimTables: focusing !== null, dimWires: focusing === 'all' });
        renderer?.emphasis(scene);
        invalidate();
    }

    // --- input --------------------------------------------------------------------------------------------------
    const pointers = new Map<number, { x: number; y: number }>();
    let press: { x: number; y: number; table: number; dragging: boolean; offset: [number, number] } | null = null;
    let pinch = 0;

    const local = (event: { clientX: number; clientY: number }) => {
        const box = host.getBoundingClientRect();
        return { x: event.clientX - box.left, y: event.clientY - box.top };
    };
    const world = (x: number, y: number) => ({ x: (x - camera.x) / camera.zoom, y: (y - camera.y) / camera.zoom });
    const tableAt = (x: number, y: number) => {
        const at = world(x, y);
        return hitTable(store, at.x, at.y);
    };
    const relationAt = (x: number, y: number) => {
        const at = world(x, y);
        return hitRelation(store, at.x, at.y, 6 / camera.zoom);
    };

    function down(event: PointerEvent) {
        if (event.button !== 0 && event.button !== 1) return;
        host.focus({ preventScroll: true });
        host.setPointerCapture(event.pointerId);
        const at = local(event);
        pointers.set(event.pointerId, at);
        if (pointers.size === 2) {
            const [a, b] = [...pointers.values()];
            pinch = Math.hypot(a.x - b.x, a.y - b.y);
            press = null;
            return;
        }
        const table = event.button === 0 ? tableAt(at.x, at.y) : -1;
        const spot = world(at.x, at.y);
        press = {
            ...at,
            table,
            dragging: false,
            offset: table < 0 ? [0, 0] : [spot.x - store.X[table], spot.y - store.Y[table]],
        };
    }

    function move(event: PointerEvent) {
        const at = local(event);
        const before = pointers.get(event.pointerId);
        if (pointers.size === 2 && before) {
            const other = [...pointers].find(([id]) => id !== event.pointerId)![1];
            pointers.set(event.pointerId, at);
            const next = Math.hypot(at.x - other.x, at.y - other.y);
            const middle = [(at.x + other.x) / 2, (at.y + other.y) / 2];
            const panned = { ...camera, x: camera.x + (at.x - before.x) / 2, y: camera.y + (at.y - before.y) / 2 };
            look(zoomAt(panned, next / (pinch || next), middle[0], middle[1]));
            pinch = next;
            return;
        }
        if (!press) {
            if (event.pointerType === 'touch') return;
            const table = tableAt(at.x, at.y);
            const relation = table < 0 ? relationAt(at.x, at.y) : -1;
            host.style.cursor = table >= 0 || relation >= 0 ? 'pointer' : 'grab';
            hover(table >= 0 ? store.ids[table] : relation >= 0 ? store.relationIds[relation] : null);
            return;
        }
        pointers.set(event.pointerId, at);
        if (!press.dragging) {
            if (Math.hypot(at.x - press.x, at.y - press.y) < SLOP) return;
            press.dragging = true;
            hold(true);
            host.style.cursor = 'grabbing';
        }
        if (press.table >= 0) {
            const spot = world(at.x, at.y);
            moveTable(store, press.table, spot.x - press.offset[0], spot.y - press.offset[1]);
            renderer?.moved(scene, press.table);
            invalidate();
        } else if (before) {
            look({ ...camera, x: camera.x + at.x - before.x, y: camera.y + at.y - before.y });
        }
    }

    function up(event: PointerEvent) {
        pointers.delete(event.pointerId);
        const done = press;
        press = null;
        if (!done) return;
        hold(false);
        host.style.cursor = 'grab';
        if (event.type === 'pointercancel') return;
        if (done.dragging) {
            if (done.table >= 0) events.dropped(store.ids[done.table], store.X[done.table], store.Y[done.table]);
            return;
        }
        if (done.table >= 0) return events.select(store.ids[done.table], 'table');
        const relation = relationAt(done.x, done.y);
        events.select(relation >= 0 ? store.relationIds[relation] : null, relation >= 0 ? 'relation' : 'table');
    }

    function wheel(event: WheelEvent) {
        event.preventDefault();
        const at = local(event);
        const step = event.deltaMode === 1 ? 16 : 1;
        look(zoomAt(camera, 2 ** (-event.deltaY * step * (event.ctrlKey ? 0.01 : 0.002)), at.x, at.y));
    }

    function key(event: KeyboardEvent) {
        if (event.target !== host) return;
        const pan = { ArrowLeft: [80, 0], ArrowRight: [-80, 0], ArrowUp: [0, 80], ArrowDown: [0, -80] }[event.key];
        if (pan) look({ ...camera, x: camera.x + pan[0], y: camera.y + pan[1] });
        else if (event.key === '+' || event.key === '=') zoomBy(1.25);
        else if (event.key === '-') zoomBy(0.8);
        else if (event.key === '0') fit();
        else return;
        event.preventDefault();
    }

    function doubleClick(event: MouseEvent) {
        const at = local(event);
        const table = tableAt(at.x, at.y);
        if (table >= 0) events.open(store.ids[table]);
    }

    const leave = () => hover(null);

    function glideTo(to: Camera) {
        if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) return look(to);
        glide = { from: camera, to, began: performance.now() };
        invalidate();
    }

    function zoomBy(factor: number) {
        glideTo(zoomAt(camera, factor, host.clientWidth / 2, host.clientHeight / 2));
    }

    function fit(animate = true) {
        const next = fitRect(extent(store), host.clientWidth, host.clientHeight);
        if (animate) glideTo(next);
        else look(next);
    }

    /** Brings tables into view. */
    function focus(ids: string[], animate = true) {
        const found = ids.flatMap((id) => store.index.get(id) ?? []);
        if (!found.length || !host.clientWidth) return;
        const boxes = {
            n: found.length,
            X: Float32Array.from(found, (i) => store.X[i]),
            Y: Float32Array.from(found, (i) => store.Y[i]),
            W: Float32Array.from(found, (i) => store.W[i]),
            H: Float32Array.from(found, (i) => store.H[i]),
        };
        const next = fitRect(extent(boxes), host.clientWidth, host.clientHeight, 0.2);
        if (animate) glideTo(next);
        else look(next);
    }

    host.addEventListener('pointerdown', down);
    host.addEventListener('pointermove', move);
    host.addEventListener('pointerup', up);
    host.addEventListener('pointercancel', up);
    host.addEventListener('pointerleave', leave);
    host.addEventListener('wheel', wheel, { passive: false });
    host.addEventListener('keydown', key);
    host.addEventListener('dblclick', doubleClick);
    const observer = new ResizeObserver(resize);
    const unsubscribe = highlight.subscribe(emphasise);
    start(true);
    observer.observe(host);
    emphasise();

    return {
        focus,
        fit,
        zoomBy,
        /** Where the view opens: fitted when that is readable, else close on the busiest table. */
        open(previous: Camera | null) {
            if (previous) return look({ ...previous, zoom: clampZoom(previous.zoom) });
            const whole = fitRect(extent(store), host.clientWidth, host.clientHeight);
            if (whole.zoom >= 0.75 || !store.n) return look(whole);
            let hub = 0;
            for (let i = 1; i < store.n; i++) {
                if (relationsOf(store, i).length > relationsOf(store, hub).length) hub = i;
            }
            const [x, y] = [store.X[hub] + store.W[hub] / 2, store.Y[hub] + store.H[hub] / 2];
            look({ zoom: 0.8, x: host.clientWidth / 2 - x * 0.8, y: host.clientHeight / 2 - y * 0.8 });
        },
        camera: () => camera,
        /** Draws again after the store's lines changed. */
        redraw() {
            renderer?.emphasis(scene);
            invalidate();
        },
        retheme(next: Theme) {
            scene.theme = next;
            // Card colours are baked into the buffers, so they are built again.
            renderer?.dispose();
            start(true);
        },
        dispose() {
            disposed = true;
            cancelAnimationFrame(frame);
            window.clearTimeout(settling);
            unsubscribe();
            observer.disconnect();
            highlight.hold(false);
            host.removeEventListener('pointerdown', down);
            host.removeEventListener('pointermove', move);
            host.removeEventListener('pointerup', up);
            host.removeEventListener('pointercancel', up);
            host.removeEventListener('pointerleave', leave);
            host.removeEventListener('wheel', wheel);
            host.removeEventListener('keydown', key);
            host.removeEventListener('dblclick', doubleClick);
            canvas.removeEventListener('webglcontextlost', lost);
            canvas.removeEventListener('webglcontextrestored', restored);
            renderer?.dispose();
            canvas.remove();
        },
    };
}

export type View = ReturnType<typeof createView>;
