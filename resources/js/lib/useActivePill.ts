import { useLayoutEffect, useRef } from 'react';

/** How long after a navigation the active row is kept in view, long enough for its group to finish opening. */
const REVEAL_MS = 400;
/** Clears the fade over the bottom of the scroller. */
const REVEAL_MARGIN = 28;

function reveal(active: HTMLElement) {
    const scroller = active.closest('nav');
    if (!scroller) return;
    const view = scroller.getBoundingClientRect();
    const row = active.getBoundingClientRect();
    const above = view.top + REVEAL_MARGIN - row.top;
    const below = row.bottom - (view.bottom - REVEAL_MARGIN);
    if (above > 0) scroller.scrollTop -= above;
    else if (below > 0) scroller.scrollTop += below;
}

/**
 * One pill slides between active items; it snaps (no transition) when the sidebar swaps context.
 * `activeKey` names the active item, `layoutKey` whatever else can move the rows.
 */
export function useActivePill(contextKey: string, activeKey: string, layoutKey: string, collapsed: boolean) {
    const ref = useRef<HTMLDivElement>(null);
    const pill = useRef<HTMLDivElement>(null);
    const lastContext = useRef(contextKey);
    const lastCollapsed = useRef(collapsed);
    const revealUntil = useRef(0);

    // Declared first so the placement below already sees the new deadline.
    useLayoutEffect(() => {
        revealUntil.current = performance.now() + REVEAL_MS;
    }, [contextKey, activeKey, collapsed]);

    useLayoutEffect(() => {
        const box = ref.current;
        const el = pill.current;
        if (!box || !el) return;
        const place = (resized: boolean) => {
            const active = box.querySelector<HTMLElement>('[aria-current="page"]');
            // An inert ancestor is a closed group, whose active item has no visible row to sit on.
            if (!active || active.closest('[inert]')) {
                el.style.opacity = '0';
                return;
            }
            if (performance.now() < revealUntil.current) reveal(active);
            const b = box.getBoundingClientRect();
            const a = active.getBoundingClientRect();
            const snap =
                resized ||
                lastContext.current !== contextKey ||
                lastCollapsed.current !== collapsed ||
                el.style.opacity !== '1';
            lastContext.current = contextKey;
            lastCollapsed.current = collapsed;
            el.style.transition = snap ? 'none' : '';
            el.style.transform = `translate(${a.left - b.left}px, ${a.top - b.top}px)`;
            el.style.width = `${a.width}px`;
            el.style.height = `${a.height}px`;
            el.style.opacity = '1';
            if (snap) {
                void el.offsetWidth;
                el.style.transition = '';
            }
        };
        place(false);

        // Groups and the sidebar itself resize over several frames, moving and stretching the rows.
        let { offsetWidth: width, offsetHeight: height } = box;
        const observer = new ResizeObserver(() => {
            if (box.offsetWidth === width && box.offsetHeight === height) return;
            ({ offsetWidth: width, offsetHeight: height } = box);
            place(true);
        });
        observer.observe(box);
        return () => observer.disconnect();
    }, [contextKey, activeKey, layoutKey, collapsed]);
    return { ref, pill };
}
