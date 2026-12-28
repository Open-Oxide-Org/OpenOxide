import { describe, expect, it } from 'vite-plus/test';
import {
    activeTab,
    closeTab,
    initialTabs,
    MAX_TERMINAL_TABS,
    openTab,
    tabLabel,
    type TerminalTabs,
    updateTab,
} from './terminalTabs';

const ids = (state: TerminalTabs) => state.tabs.map((tab) => tab.id);

describe('terminal tabs', () => {
    it('opens a fresh session on the active tab’s target', () => {
        const first = updateTab(initialTabs({ shell: 'sh', composeService: 'db' }), 1, {
            status: 'connected',
            attempt: 3,
        });
        const state = openTab(first);

        expect(state.activeId).toBe(2);
        expect(activeTab(state)).toMatchObject({ shell: 'sh', composeService: 'db', status: 'connecting', attempt: 0 });
        expect(state.tabs.map(tabLabel)).toEqual(['db 1', 'db 2']);
    });

    it('stops at the tab limit', () => {
        let state = initialTabs({ shell: 'bash' });
        for (let i = 0; i < MAX_TERMINAL_TABS + 3; i++) state = openTab(state);

        expect(state.tabs).toHaveLength(MAX_TERMINAL_TABS);
    });

    it('moves to a neighbour only when the active tab closes', () => {
        const three = openTab(openTab(initialTabs({ shell: 'bash' })));

        expect(closeTab(three, 1).activeId).toBe(3);
        expect(closeTab(three, 3).activeId).toBe(2);
        expect(closeTab({ ...three, activeId: 2 }, 2).activeId).toBe(3);
        expect(ids(closeTab(three, 2))).toEqual([1, 3]);
    });

    it('keeps the last tab and never reuses a number', () => {
        const one = initialTabs({ shell: 'bash' });
        expect(closeTab(one, 1)).toBe(one);
        expect(ids(openTab(closeTab(openTab(one), 2)))).toEqual([1, 3]);
    });
});
