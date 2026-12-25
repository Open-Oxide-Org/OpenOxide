import type { UIEvent } from 'react';

const idle = new WeakMap<HTMLElement, number>();

/** Marks a `.scrollbar-while-scrolling` element straight on the DOM, so a scroll never re-renders. */
export function revealScrollbar(event: UIEvent<HTMLElement>) {
    const element = event.currentTarget;
    element.dataset.scrolling = '';
    window.clearTimeout(idle.get(element));
    idle.set(
        element,
        window.setTimeout(() => delete element.dataset.scrolling, 800),
    );
}
