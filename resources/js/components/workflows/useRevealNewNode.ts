import { useReactFlow, useStoreApi } from '@xyflow/react';
import { useCallback, useEffect, useRef, useState } from 'react';
import type { FlowNode } from './WorkflowNodeCard';

const PAN_MS = 400;
const HIGHLIGHT_MS = 1600;
const READABLE_ZOOM = 0.85;

/**
 * Brings a step that was just added into view. Its config sheet opens at the same time, so the step is
 * first centred in the canvas left of the sheet, then in the whole canvas and highlighted once it closes.
 */
export function useRevealNewNode(nodes: FlowNode[], openId: string | null) {
    const { setCenter, getZoom } = useReactFlow();
    const store = useStoreApi();
    const pending = useRef<{ id: string; panned: boolean } | null>(null);
    const [highlightedId, setHighlightedId] = useState<string | null>(null);

    const reveal = useCallback((id: string) => {
        pending.current = { id, panned: false };
        setHighlightedId(null);
    }, []);

    const centerOn = useCallback(
        (node: FlowNode, coveredFrom?: number) => {
            const { width = 0, height = 0 } = node.measured ?? {};
            const zoom = Math.max(getZoom(), READABLE_ZOOM);
            const canvas = store.getState().domNode?.getBoundingClientRect();
            let shift = 0;
            if (canvas && coveredFrom !== undefined) {
                const visible = Math.min(coveredFrom - canvas.left, canvas.width);
                if (visible > width * zoom) shift = (canvas.width - visible) / 2;
            }
            const still = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
            void setCenter(node.position.x + width / 2 + shift / zoom, node.position.y + height / 2, {
                zoom,
                duration: still ? 0 : PAN_MS,
                // The default flight zooms out on the way, which reads as a jump.
                interpolate: 'linear',
            });
        },
        [setCenter, getZoom, store],
    );

    useEffect(() => {
        const target = pending.current;
        if (!target) return;
        const node = nodes.find((candidate) => candidate.id === target.id);
        if (!node) {
            pending.current = null;
            return;
        }
        if (!node.measured?.width) return;
        if (openId !== target.id) {
            pending.current = null;
            centerOn(node);
            setHighlightedId(node.id);
        } else if (!target.panned) {
            target.panned = true;
            // `offsetLeft` is where the sheet comes to rest, even while it is still sliding in.
            centerOn(node, document.querySelector<HTMLElement>('[data-slot="sheet-content"]')?.offsetLeft);
        }
    }, [nodes, openId, centerOn]);

    useEffect(() => {
        if (!highlightedId) return;
        const timer = window.setTimeout(() => setHighlightedId(null), HIGHLIGHT_MS);
        return () => window.clearTimeout(timer);
    }, [highlightedId]);

    return { reveal, highlightedId };
}
