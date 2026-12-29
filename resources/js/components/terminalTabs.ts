export const MAX_TERMINAL_TABS = 8;

export type TerminalShell = 'bash' | 'sh';
export type TerminalStatus = 'connecting' | 'connected' | 'closed' | 'error';

/** What carries a session, as the server reports it. */
export type TerminalTransport = 'agent' | 'ssh' | 'ssh_fallback';

export const TRANSPORT_LABEL: Record<TerminalTransport, string> = {
    agent: 'Agent',
    ssh: 'SSH',
    ssh_fallback: 'SSH fallback',
};

export interface TerminalTarget {
    shell: TerminalShell;
    composeService?: string;
    taskId?: string;
}

export interface TerminalTab extends TerminalTarget {
    id: number;
    /** Bumped to restart the tab's session. */
    attempt: number;
    status: TerminalStatus;
    error: string | null;
    transport: TerminalTransport | null;
}

export interface TerminalTabs {
    tabs: TerminalTab[];
    activeId: number;
    /** Never reused, so a closed tab's label doesn't come back. */
    nextId: number;
}

const newTab = (id: number, { shell, composeService, taskId }: TerminalTarget): TerminalTab => ({
    id,
    shell,
    composeService,
    taskId,
    attempt: 0,
    status: 'connecting',
    error: null,
    transport: null,
});

export function initialTabs(target: TerminalTarget): TerminalTabs {
    return { tabs: [newTab(1, target)], activeId: 1, nextId: 2 };
}

export function activeTab({ tabs, activeId }: TerminalTabs): TerminalTab {
    return tabs.find((tab) => tab.id === activeId) ?? tabs[0];
}

export const tabLabel = (tab: TerminalTab) => `${tab.composeService ?? tab.shell} ${tab.id}`;

/** Opens another session on the same target as the active tab. */
export function openTab(state: TerminalTabs): TerminalTabs {
    if (state.tabs.length >= MAX_TERMINAL_TABS) return state;
    const tab = newTab(state.nextId, activeTab(state));
    return { tabs: [...state.tabs, tab], activeId: tab.id, nextId: state.nextId + 1 };
}

/** The last tab stays: closing it means closing the terminal. */
export function closeTab(state: TerminalTabs, id: number): TerminalTabs {
    const index = state.tabs.findIndex((tab) => tab.id === id);
    if (index === -1 || state.tabs.length === 1) return state;
    const tabs = state.tabs.filter((tab) => tab.id !== id);
    const activeId = state.activeId === id ? tabs[Math.min(index, tabs.length - 1)].id : state.activeId;
    return { ...state, tabs, activeId };
}

export function updateTab(state: TerminalTabs, id: number, patch: Partial<TerminalTab>): TerminalTabs {
    return { ...state, tabs: state.tabs.map((tab) => (tab.id === id ? { ...tab, ...patch } : tab)) };
}
