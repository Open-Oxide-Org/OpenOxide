import { renderToStaticMarkup } from 'react-dom/server';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vite-plus/test';
import { isSearchable, moveHighlight, searchAfterPause, type PackageCandidate } from './packageSearch';
import { PackageCards } from './PackageCards';
import { popularFor } from './popularPackages';

describe('package search', () => {
    beforeEach(() => {
        vi.useFakeTimers();
    });
    afterEach(() => {
        vi.useRealTimers();
    });

    it('asks only about parts of package names', () => {
        expect(['ht', 'g++', 'python3.12'].every(isSearchable)).toBe(true);
        expect(['h', '-y', 'a b', 'a;b', 'a'.repeat(65)].some(isSearchable)).toBe(false);
    });

    it('wraps the highlight around the list', () => {
        expect(moveHighlight(-1, 'ArrowDown', 3)).toBe(0);
        expect(moveHighlight(2, 'ArrowDown', 3)).toBe(0);
        expect(moveHighlight(-1, 'ArrowUp', 3)).toBe(2);
        expect(moveHighlight(1, 'ArrowUp', 3)).toBe(0);
        expect(moveHighlight(0, 'ArrowDown', 0)).toBe(-1);
    });

    it('asks once typing pauses', async () => {
        const find = vi.fn(async () => [{ name: 'htop', summary: '' }]);
        const found = vi.fn();
        const stop = searchAfterPause('ht', find, found);
        vi.advanceTimersByTime(100);
        stop();
        searchAfterPause('htop', find, found);
        await vi.advanceTimersByTimeAsync(250);
        expect(find).toHaveBeenCalledTimes(1);
        expect(found).toHaveBeenCalledWith([{ name: 'htop', summary: '' }]);
    });

    it('drops the reply to a query that was replaced', async () => {
        let reply: (matches: PackageCandidate[]) => void = () => {};
        const found = vi.fn();
        const stop = searchAfterPause('ht', () => new Promise((resolve) => (reply = resolve)), found);
        await vi.advanceTimersByTimeAsync(250);
        stop();
        reply([{ name: 'stale', summary: '' }]);
        await vi.advanceTimersByTimeAsync(0);
        expect(found).not.toHaveBeenCalled();
    });

    it('lists cards, marking the picked and the installed ones', () => {
        const html = renderToStaticMarkup(
            <PackageCards
                id="list"
                label="Search results"
                packages={[
                    { name: 'htop', summary: 'process viewer' },
                    { name: 'htop-extra', summary: '' },
                ]}
                stateOf={(name) => ({ kind: name === 'htop' ? 'installed' : 'idle' })}
                busy={false}
                selected="htop-extra"
                highlighted={-1}
                onPick={() => {}}
                onInstall={() => {}}
                onDismiss={() => {}}
                onOpenLog={() => {}}
            />,
        );
        expect(html).toContain('process viewer');
        expect(html.match(/Installed/g)).toHaveLength(1);
        expect(html).toContain('aria-label="Install htop-extra"');
        expect(html).not.toContain('aria-label="Install htop"');
        expect(html).toMatch(/id="package-card-1"[^>]*aria-selected="true"/);
    });

    it('names popular packages the way each manager does', () => {
        const names = (manager: string) => popularFor(manager).map((entry) => entry.name);
        expect(names('apt')).toContain('dnsutils');
        expect(names('dnf')).toContain('bind-utils');
        expect(names('dnf')).not.toContain('build-essential');
    });
});
