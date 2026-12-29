import {
    AlignLeft,
    Archive,
    Binary,
    CodeXml,
    CornerUpRight,
    Image,
    KeyRound,
    type LucideIcon,
    Plug,
    SquareTerminal,
} from 'lucide-react';
import { cn } from '../../../../lib/utils';
import { type FileEntry, isFolder } from './api';

interface Look {
    icon: LucideIcon;
    tone: string;
}

/** What an icon is chosen by. */
type Drawn = Pick<FileEntry, 'name' | 'type' | 'target_type' | 'mode'>;

const QUIET = 'text-muted-foreground';

const LOOKS: [RegExp, Look][] = [
    [
        /\.(tar|gz|tgz|zip|xz|bz2|zst|7z|rar|deb|rpm)$/i,
        { icon: Archive, tone: 'text-amber-700 dark:text-amber-300/80' },
    ],
    [/\.(png|jpe?g|gif|webp|svg|ico|bmp|avif)$/i, { icon: Image, tone: 'text-teal-700 dark:text-teal-300/80' }],
    [/\.(pem|key|crt|cer|pub|p12|pfx)$/i, { icon: KeyRound, tone: 'text-rose-700 dark:text-rose-300/80' }],
    [
        /\.(sh|bash|zsh|py|js|jsx|ts|tsx|rs|go|rb|php|c|h|cpp|java|sql|html|css|json|ya?ml|toml|xml)$/i,
        { icon: CodeXml, tone: 'text-violet-700 dark:text-violet-300/80' },
    ],
    [/\.(so|a|o|bin|img|iso|db|sqlite)(\.[\d.]+)?$/i, { icon: Binary, tone: QUIET }],
];

function lookOf(entry: Drawn): Look {
    if (entry.type === 'other') return { icon: Plug, tone: QUIET };
    const known = LOOKS.find(([pattern]) => pattern.test(entry.name))?.[1];
    if (known) return known;
    // Any execute bit. A link always carries all of them, so its mode says nothing.
    const runs = entry.type === 'file' && /[1357]/.test(entry.mode.slice(-3));
    return { icon: runs ? SquareTerminal : AlignLeft, tone: QUIET };
}

/** Drawn rather than an outline icon, so folders read as folders at any size. */
export function FolderGlyph({ open = false, className }: { open?: boolean; className?: string }) {
    return (
        <svg aria-hidden viewBox="0 0 64 52" className={cn('shrink-0', className)}>
            <path
                className="fill-[color-mix(in_oklab,var(--info-solid)_62%,#64748b)] dark:fill-[color-mix(in_oklab,var(--info-solid)_42%,#1e293b)]"
                d={`M3 9a6 6 0 0 1 6-6h13.4a6 6 0 0 1 4.3 1.8l2.8 2.9A4 4 0 0 0 32.4 9H${open ? '49a6 6 0 0 1 6 6v20l-10 14H9a6 6 0 0 1-6-6z' : '55a6 6 0 0 1 6 6v20H3z'}`}
            />
            <path
                className="fill-[color-mix(in_oklab,var(--info-solid)_54%,#dbe4f0)] dark:fill-[color-mix(in_oklab,var(--info-solid)_60%,#475569)]"
                d={
                    open
                        ? 'M12.6 25.2A6 6 0 0 1 18.3 21H59a4 4 0 0 1 3.8 5.2l-6 18.6A6 6 0 0 1 51 49H9a4 4 0 0 1-3.8-5.2z'
                        : 'M3 20a5 5 0 0 1 5-5h48a5 5 0 0 1 5 5v23a6 6 0 0 1-6 6H9a6 6 0 0 1-6-6z'
                }
            />
            {!open && (
                <path
                    className="fill-none stroke-white/40 dark:stroke-white/20"
                    d="M4 20a4.5 4.5 0 0 1 4.5-4.5h47A4.5 4.5 0 0 1 60 20"
                />
            )}
        </svg>
    );
}

function PageGlyph({ look: { icon: Icon, tone } }: { look: Look }) {
    return (
        <span className="relative block h-14 w-11">
            <svg aria-hidden viewBox="0 0 44 56" className="size-full">
                <path
                    className="fill-white stroke-zinc-300 dark:fill-zinc-800 dark:stroke-zinc-600"
                    d="M6 1.5h21.5l14 14V50a4.5 4.5 0 0 1-4.5 4.5H6A4.5 4.5 0 0 1 1.5 50V6A4.5 4.5 0 0 1 6 1.5z"
                />
                <path
                    className="fill-zinc-100 stroke-zinc-300 dark:fill-zinc-700 dark:stroke-zinc-600"
                    strokeLinejoin="round"
                    d="M27.5 1.5V12a3.5 3.5 0 0 0 3.5 3.5h10.5z"
                />
            </svg>
            <Icon
                aria-hidden
                strokeWidth={1.75}
                className={cn('absolute inset-x-0 bottom-3 mx-auto size-[18px]', tone)}
            />
        </span>
    );
}

/** What a grid tile leads with: the folder or page itself, drawn large. */
export function EntryGlyph({ entry }: { entry: FileEntry }) {
    return (
        <span className="relative grid h-14 place-items-center">
            {isFolder(entry) ? <FolderGlyph className="h-[52px] w-16" /> : <PageGlyph look={lookOf(entry)} />}
            {entry.type === 'symlink' && (
                <span className="absolute -bottom-1 -left-1 grid size-[18px] place-items-center rounded-full border border-border bg-card text-foreground shadow-xs">
                    <CornerUpRight aria-hidden strokeWidth={2.25} className="size-2.5" />
                </span>
            )}
        </span>
    );
}

/** The same, at the size of a line of text. */
export function EntryIcon({ entry }: { entry: Drawn }) {
    if (isFolder(entry)) return <FolderGlyph className="h-[13px] w-4" />;
    const { icon: Icon, tone } = lookOf(entry);
    return <Icon aria-hidden strokeWidth={1.75} className={cn('size-4 shrink-0', tone)} />;
}
