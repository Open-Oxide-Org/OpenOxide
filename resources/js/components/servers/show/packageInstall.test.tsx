import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vite-plus/test';
import { PackageCards } from './PackageCards';
import { failureReason, type InstallState, logTail } from './packageInstall';

const EXITED = 'The package manager exited with 100; see the log.';

function render(state: InstallState, busy = false) {
    const ignore = () => {};
    return renderToStaticMarkup(
        <PackageCards
            id="list"
            label="Popular"
            packages={[{ name: 'htop', summary: 'process viewer' }]}
            stateOf={() => state}
            selected=""
            highlighted={-1}
            busy={busy}
            onPick={ignore}
            onInstall={ignore}
            onDismiss={ignore}
        />,
    );
}

describe('package install cards', () => {
    it('reads the end of a log as a terminal shows it', () => {
        expect(logTail('one\n\ntwo\r\n 10%\r 90%\n\u001b[32mthree\u001b[0m\n', 2)).toEqual([' 90%', 'three']);
        expect(logTail('')).toEqual([]);
    });

    it('prefers what the package manager said over the exit code', () => {
        expect(failureReason('Reading package lists...\nE: Unable to locate package nope\n', EXITED)).toBe(
            'Unable to locate package nope',
        );
        expect(failureReason('No match for argument: nope\nError: Unable to find a match: nope\n', EXITED)).toBe(
            'No match for argument: nope',
        );
        expect(failureReason('nothing useful\n', EXITED)).toBe(EXITED);
    });

    it('shows progress in place of the button and leaves the output to the package view', () => {
        const html = render({ kind: 'installing' }, true);
        expect(html).toContain('Installing…');
        expect(html).not.toContain('role="log"');
        expect(html).not.toContain('Install htop');
    });

    it('gives the reason and a retry on a failure', () => {
        const html = render({
            kind: 'failed',
            failure: {
                run: {
                    id: 1,
                    operation: 'install',
                    packages: ['htop'],
                    status: 'failed',
                    message: EXITED,
                    exit_code: 100,
                    created_at: '',
                    finished_at: null,
                },
                reason: 'Could not get lock',
                tail: ['Reading package lists...', 'E: Could not get lock'],
            },
        });
        expect(html).toContain('Could not get lock');
        expect(html).not.toContain('Reading package lists...');
        expect(html).toContain('aria-label="Retry htop"');
    });
});
