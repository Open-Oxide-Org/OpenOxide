import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vite-plus/test';
import { FileTypeIcon } from './FileTypeIcon';

const icon = (path: string) => renderToStaticMarkup(<FileTypeIcon path={path} />);

describe('FileTypeIcon', () => {
    it('goes by the file name, not its folder', () => {
        expect(icon('app.ts/notes')).toBe(icon('notes'));
        expect(icon('src/index.ts')).toBe(icon('index.ts'));
    });

    it('puts whole names before extensions', () => {
        expect(icon('package-lock.json')).not.toBe(icon('package.json'));
        expect(icon('docker-compose.yml')).toBe(icon('Dockerfile'));
        expect(icon('.env.local')).toBe(icon('.env'));
    });

    it('tells the common languages apart', () => {
        const names = ['a.ts', 'a.tsx', 'a.js', 'a.json', 'a.css', 'a.html', 'a.md', 'a.yml', 'a.toml', 'a.rs'];
        names.push('a.py', 'a.go', 'a.sh', 'a.sql', '.env', '.gitignore', 'Dockerfile', 'a.unknown');
        expect(new Set(names.map(icon)).size).toBe(names.length);
    });
});
