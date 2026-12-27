import type { CodeLanguage } from '../../../../lib/codemirror';

const LANGUAGES: [RegExp, CodeLanguage][] = [
    [/\.(ya?ml)$/i, 'yaml'],
    [/\.toml$/i, 'toml'],
    [/\.(json|jsonc)$/i, 'json'],
    [/\.sql$/i, 'sql'],
    [/\.(sh|bash|zsh)$|^\.(bashrc|bash_profile|profile|zshrc)$/i, 'shell'],
    [/\.(js|jsx|mjs|cjs|ts|tsx)$/i, 'javascript'],
    [/\.py$/i, 'python'],
    [/nginx.*\.conf$|\.nginx$/i, 'nginx'],
    [/^Dockerfile|\.dockerfile$/i, 'dockerfile'],
    [/\.(conf|cfg|cnf|ini|properties|env|service|socket|timer|mount)$|^\.env/i, 'properties'],
];

export function languageFor(path: string, text: string): CodeLanguage {
    const name = path.slice(path.lastIndexOf('/') + 1);
    if (path.includes('/nginx/') && name.endsWith('.conf')) return 'nginx';
    const known = LANGUAGES.find(([pattern]) => pattern.test(name))?.[1];
    return known ?? (text.startsWith('#!') && /sh\b/.test(text.split('\n', 1)[0]) ? 'shell' : 'plain');
}

export function formatSize(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    const units = ['KiB', 'MiB', 'GiB', 'TiB'];
    let value = bytes / 1024;
    let unit = 0;
    while (value >= 1024 && unit < units.length - 1) {
        value /= 1024;
        unit += 1;
    }
    return `${value >= 100 ? Math.round(value) : value.toFixed(1)} ${units[unit]}`;
}

// Building a formatter costs far more than using one, and a scroll asks for hundreds of dates.
const moment = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

/** Takes seconds since the Unix epoch, 0 where there is no time to show. */
export const formatModified = (seconds: number) => (seconds ? moment.format(seconds * 1000) : '—');
