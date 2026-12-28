import {
    Archive,
    Braces,
    CodeXml,
    Database,
    FileText,
    GitBranch,
    Hash,
    Image,
    KeyRound,
    LockKeyhole,
    type LucideIcon,
    Settings,
    SquareTerminal,
    Table2,
    Type,
} from 'lucide-react';
import { cn } from '../../lib/utils';

/** Strokes of a 4 by 6 letter. Drawn, so they look the same in every font and never read as text. */
const LETTERS = {
    C: 'M4 1C3.5.3 2.9 0 2.1 0 .8 0 0 1.2 0 3s.8 3 2.1 3c.8 0 1.4-.3 1.9-1',
    D: 'M0 0v6h1.6C3.2 6 4 4.7 4 3S3.2 0 1.6 0z',
    G: 'M4 1C3.6.4 2.9 0 2.1 0 .8 0 0 1.2 0 3s.8 3 2.1 3C3.3 6 4 5.2 4 4.2V3.4H2.3',
    H: 'M0 0v6M4 0v6M0 3h4',
    J: 'M3.5 0v4.2C3.5 5.4 2.8 6 1.8 6 .9 6 .3 5.6 0 4.9',
    M: 'M0 6V0l2 3 2-3v6',
    O: 'M2 0C.7 0 0 1.2 0 3s.7 3 2 3 2-1.2 2-3-.7-3-2-3z',
    P: 'M0 6V0h2.2a1.75 1.75 0 0 1 0 3.5H0',
    R: 'M0 6V0h2.2a1.6 1.6 0 0 1 0 3.2H0M2 3.2 4 6',
    S: 'M4 .8C3.5.2 2.8 0 2 0 .9 0 0 .6 0 1.5c0 1.9 4 1.1 4 3C4 5.4 3.1 6 2 6 1.2 6 .5 5.8 0 5.2',
    T: 'M0 0h4M2 0v6',
    Y: 'M0 0l2 3 2-3M2 3v3',
} as const;

type Letter = keyof typeof LETTERS;

type Look =
    | { kind: 'tile'; letters: Letter[]; tile: string; ink?: string }
    | { kind: 'icon'; icon: LucideIcon; tone: string }
    | { kind: 'react' | 'docker'; tone: string };

const tile = (letters: Letter[], tile: string, ink?: string): Look => ({ kind: 'tile', letters, tile, ink });
const icon = (icon: LucideIcon, tone: string): Look => ({ kind: 'icon', icon, tone });

const PLAIN = icon(FileText, 'text-slate-500 dark:text-slate-400');
const SETTINGS = icon(Settings, 'text-slate-500 dark:text-slate-400');

/** The first match wins, so whole names come before extensions. */
const LOOKS: [RegExp, Look][] = [
    [
        /^(dockerfile|containerfile)|\.dockerfile$|^\.dockerignore$|^(docker-)?compose[\w.-]*\.ya?ml$/i,
        { kind: 'docker', tone: 'text-[#1d8fe0] dark:text-[#2496ed]' },
    ],
    [/^\.git(ignore|attributes|modules|keep)$/i, icon(GitBranch, 'text-[#f05133]')],
    [/^\.env|\.env$/i, icon(Settings, 'text-lime-600 dark:text-lime-400')],
    [
        /\.lock$|^(package-lock\.json|pnpm-lock\.yaml|go\.sum)$/i,
        icon(LockKeyhole, 'text-amber-600 dark:text-amber-400'),
    ],
    [/\.(tsx|jsx)$/i, { kind: 'react', tone: 'text-cyan-600 dark:text-[#61dafb]' }],
    [/\.[mc]?ts$/i, tile(['T', 'S'], '#3178c6')],
    [/\.[mc]?js$/i, tile(['J', 'S'], '#f7df1e', '#1f2937')],
    [/\.(json|jsonc|json5)$/i, icon(Braces, 'text-yellow-600 dark:text-[#eab308]')],
    [/\.(css|scss|sass|less)$/i, icon(Hash, 'text-sky-600 dark:text-[#38bdf8]')],
    [/\.(html?|vue|svelte|astro)$/i, icon(CodeXml, 'text-[#e34f26] dark:text-[#f16529]')],
    [/\.xml$/i, icon(CodeXml, 'text-orange-600 dark:text-orange-400')],
    [/\.mdx?$/i, tile(['M', 'D'], '#64748b')],
    [/\.ya?ml$/i, tile(['Y'], '#e11d48')],
    [/^go\.mod$|\.go$/i, tile(['G', 'O'], '#0891b2')],
    [/\.rs$/i, tile(['R', 'S'], '#c2410c')],
    [/\.pyi?$/i, tile(['P', 'Y'], '#3776ab')],
    [/\.rb$|^(gemfile|rakefile)$/i, tile(['R'], '#cc342d')],
    [/\.php$/i, tile(['P', 'H'], '#6d72b0')],
    [/\.(c|h|cc|cpp|hpp|cs)$/i, tile(['C'], '#5c6bc0')],
    [/\.java$/i, tile(['J'], '#c2570c')],
    [/\.toml$/i, icon(Settings, 'text-[#9c4221] dark:text-orange-300')],
    [/\.(sh|bash|zsh|fish|ps1|bat)$|^makefile$/i, icon(SquareTerminal, 'text-emerald-600 dark:text-emerald-400')],
    [/\.(sql|prisma|db|sqlite)$/i, icon(Database, 'text-indigo-600 dark:text-indigo-400')],
    [/\.(csv|tsv)$/i, icon(Table2, 'text-green-600 dark:text-green-400')],
    [/\.(png|jpe?g|gif|webp|svg|ico|bmp|avif)$/i, icon(Image, 'text-violet-600 dark:text-violet-400')],
    [/\.(woff2?|ttf|otf|eot)$/i, icon(Type, 'text-rose-600 dark:text-rose-400')],
    [/\.(pem|key|crt|cer|pub|p12|pfx)$/i, icon(KeyRound, 'text-amber-600 dark:text-amber-400')],
    [/\.(tar|gz|tgz|zip|xz|bz2|zst|7z|rar)$/i, icon(Archive, 'text-amber-700 dark:text-amber-300')],
    [/\.(conf|cfg|cnf|ini|properties)$|^\.[^.]+(rc|ignore|config)$/i, SETTINGS],
];

const lookOf = (name: string): Look => LOOKS.find(([pattern]) => pattern.test(name))?.[1] ?? PLAIN;

/** A file's kind at the size of a line of text, told from its name. */
export function FileTypeIcon({ path, className }: { path: string; className?: string }) {
    const look = lookOf(path.slice(path.lastIndexOf('/') + 1));
    const size = cn('size-4 shrink-0', className);

    if (look.kind === 'icon') {
        const { icon: Icon, tone } = look;
        return <Icon aria-hidden strokeWidth={2} className={cn(size, tone)} />;
    }
    if (look.kind === 'tile') {
        const left = look.letters.length === 1 ? 6 : 3;
        return (
            <svg aria-hidden viewBox="0 0 16 16" className={size}>
                <rect x="1" y="1" width="14" height="14" rx="2.5" fill={look.tile} />
                <g
                    fill="none"
                    stroke={look.ink ?? '#fff'}
                    strokeWidth="1.35"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                >
                    {look.letters.map((letter, index) => (
                        <path key={letter} d={LETTERS[letter]} transform={`translate(${left + index * 6} 5)`} />
                    ))}
                </g>
            </svg>
        );
    }
    if (look.kind === 'react') {
        return (
            <svg aria-hidden viewBox="0 0 16 16" className={cn(size, look.tone)}>
                <circle cx="8" cy="8" r="1.4" fill="currentColor" />
                <g fill="none" stroke="currentColor">
                    {[0, 60, 120].map((turn) => (
                        <ellipse key={turn} cx="8" cy="8" rx="7" ry="2.7" transform={`rotate(${turn} 8 8)`} />
                    ))}
                </g>
            </svg>
        );
    }
    return (
        <svg aria-hidden viewBox="0 0 16 16" fill="currentColor" className={cn(size, look.tone)}>
            <path d="M2.2 5.7h2v2h-2zM4.6 5.7h2v2h-2zM7 5.7h2v2H7zM9.4 5.7h2v2h-2zM4.6 3.3h2v2h-2zM7 3.3h2v2H7z" />
            <path d="M.8 8.4h11.7c.4-.9.3-1.8-.3-2.6 1.1.1 1.7.7 2 1.5.6-.1 1.1 0 1.5.3-.5 1-1.3 1.3-2.3 1.3-1.1 3-3.5 4.4-6.7 4.4-3.5 0-5.7-1.7-5.9-4.9z" />
        </svg>
    );
}
