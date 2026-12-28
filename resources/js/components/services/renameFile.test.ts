import { describe, expect, it } from 'vite-plus/test';
import { renamed, renameError } from './renameFile';

describe('renameError', () => {
    const check = (name: string) => renameError('lib/email.ts', name, (path) => path === 'lib/seo.ts');

    it('takes any free file name, and the one it has', () => {
        expect(check('mail.ts')).toBeNull();
        expect(check('email.ts')).toBeNull();
    });

    it('refuses what the server would refuse', () => {
        for (const name of ['', '.', '..', 'a/b.ts', 'a\\b', 'a\tb', '.GIT', 'é'.repeat(126)]) {
            expect(check(name), name).not.toBeNull();
        }
    });

    it('refuses the name of a neighbour, not of a file elsewhere', () => {
        expect(check('seo.ts')).toBe('seo.ts already exists here.');
        expect(renameError('app/email.ts', 'seo.ts', (path) => path === 'lib/seo.ts')).toBeNull();
    });
});

describe('renamed', () => {
    it('keeps the folder', () => {
        expect(renamed('lib/email.ts', 'mail.ts')).toBe('lib/mail.ts');
        expect(renamed('README.md', 'NOTES.md')).toBe('NOTES.md');
    });
});
