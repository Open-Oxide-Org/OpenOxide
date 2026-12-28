import { describe, expect, it } from 'vite-plus/test';
import { folderHints, patchOperation, repoRows, repoTree, replacedByVariables, toEditor } from './patches';

describe('replacedByVariables', () => {
    it('matches the .env beside the compose file of a stack', () => {
        expect(replacedByVariables({ kind: 'compose', build_path: null }, '.env')).toBe(true);
        expect(replacedByVariables({ kind: 'compose', build_path: './deploy/compose.yml' }, 'deploy/.env')).toBe(true);
    });

    it('leaves other files and applications alone', () => {
        expect(replacedByVariables({ kind: 'compose', build_path: 'deploy/compose.yml' }, '.env')).toBe(false);
        expect(replacedByVariables({ kind: 'compose', build_path: null }, 'app/.env')).toBe(false);
        expect(replacedByVariables({ kind: 'app', build_path: null }, '.env')).toBe(false);
    });
});

describe('repoRows', () => {
    const tree = repoTree([{ path: 'z.txt' }, { path: 'src/b/c.rs' }, { path: 'src/a.rs' }]);

    it('lists folders first and keeps closed ones closed', () => {
        expect(repoRows(tree, new Set()).map((row) => row.path)).toEqual(['src', 'z.txt']);
    });

    it('shows what is inside the open folders, one level deeper', () => {
        expect(repoRows(tree, new Set(['src'])).map((row) => [row.path, row.depth, row.folder])).toEqual([
            ['src', 0, true],
            ['src/b', 1, true],
            ['src/a.rs', 1, false],
            ['z.txt', 0, false],
        ]);
    });
});

describe('toEditor', () => {
    it('turns every line ending into one', () => {
        expect(toEditor('a\r\nb\rc\n')).toBe('a\nb\nc\n');
    });
});

describe('patchOperation', () => {
    const listing = { files: [{ path: 'Dockerfile', blob: 'a', size: 1 }], truncated: false, unavailable: null };
    const blank = { operation: 'create', path: '' } as const;
    const infer = (path: string, original: Parameters<typeof patchOperation>[1], from: typeof listing | null) =>
        patchOperation({ path, deletes: false }, original, from);

    it('tells new files from the ones the repository has', () => {
        expect(infer('Dockerfile', blank, listing)).toBe('update');
        expect(infer('config/app.yml', blank, listing)).toBe('create');
        expect(infer('config/app.yml', { operation: 'update', path: 'Dockerfile' }, listing)).toBe('create');
    });

    it('keeps the operation of an opened path, with or without a file list', () => {
        for (const from of [listing, { ...listing, files: [] }, null]) {
            expect(infer('gone.txt', { operation: 'update', path: 'gone.txt' }, from)).toBe('update');
            expect(infer('Dockerfile', { operation: 'create', path: 'Dockerfile' }, from)).toBe('create');
        }
    });

    it('deletes only when asked to', () => {
        const original = { operation: 'update', path: 'Dockerfile' } as const;
        expect(patchOperation({ path: 'Dockerfile', deletes: true }, original, listing)).toBe('delete');
    });
});

describe('folderHints', () => {
    it('names folders only where file names repeat, as few as it takes', () => {
        const hints = folderHints([
            'page.tsx',
            'app/blog/page.tsx',
            'app/a/x/route.ts',
            'app/b/x/route.ts',
            'lib/seo.ts',
        ]);
        expect(Object.fromEntries(hints)).toEqual({
            'page.tsx': '/',
            'app/blog/page.tsx': 'blog',
            'app/a/x/route.ts': 'a/x',
            'app/b/x/route.ts': 'b/x',
        });
    });
});
