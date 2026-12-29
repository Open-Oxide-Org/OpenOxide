import { Loader2 } from 'lucide-react';
import { type FormEvent, type KeyboardEvent, useEffect, useMemo, useRef, useState } from 'react';
import { cn } from '../../../lib/utils';
import { SHEET_INPUT_CLS, SheetField } from '../../shared/SheetFields';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '../../ui/sheet';
import { InstallDetail } from './InstallDetail';
import { cardId, PackageCards } from './PackageCards';
import { useCardInstalls } from './packageInstall';
import { PackageRunSheet, type usePackageRuns } from './PackageRunSheet';
import { moveHighlight, type PackageCandidate, useInstalledNames, usePackageSearch } from './packageSearch';
import { popularFor } from './popularPackages';

export function InstallPackageSheet({
    serverId,
    open,
    onClose,
    serverName,
    manager,
    runs,
}: {
    serverId: number;
    open: boolean;
    onClose: () => void;
    serverName: string;
    manager: string;
    runs: ReturnType<typeof usePackageRuns>;
}) {
    const [name, setName] = useState('');
    // What was last typed; picking a card changes the name but keeps the list it was picked from.
    const [typed, setTyped] = useState('');
    const [error, setError] = useState<string>();
    const [highlighted, setHighlighted] = useState(-1);
    const input = useRef<HTMLInputElement>(null);
    /** The package whose own view covers the list. */
    const [viewing, setViewing] = useState<PackageCandidate | null>(null);

    const browsing = typed.trim() === '';
    const { matches, searching } = usePackageSearch(serverId, typed, open);
    const popular = useMemo(() => popularFor(manager), [manager]);
    const shown = browsing ? popular : matches;
    const lookup = useInstalledNames(
        serverId,
        shown.map((entry) => entry.name),
        open,
    );
    const installed = lookup?.installed ?? new Set<string>();
    const installs = useCardInstalls(runs, open);
    // Popular ones wait for the answer, so an installed package never flashes up as missing.
    const missing = popular.filter((entry) => !installed.has(entry.name) || installs.done.has(entry.name));
    const listed = browsing ? (lookup ? missing : []) : matches;
    const unlisted = installs.pinned.filter((pinned) => !listed.some((entry) => entry.name === pinned));
    const cards = [
        ...unlisted.map((pinned) => popular.find((entry) => entry.name === pinned) ?? { name: pinned, summary: '' }),
        ...listed,
    ];
    const heading = !browsing ? 'Search results' : lookup?.known === false ? 'Popular' : 'Popular, not installed';
    const loading = searching || (browsing && !lookup);
    const listKey = cards.map((entry) => entry.name).join();

    useEffect(() => setHighlighted(-1), [listKey]);

    useEffect(() => {
        if (!open) return;
        setName('');
        setTyped('');
        setError(undefined);
        setViewing(null);
    }, [open]);

    const stateOf = (asked: string) => installs.stateOf(asked, installed.has(asked));

    const view = (picked: string) => {
        setName(picked);
        setError(undefined);
        setViewing(cards.find((entry) => entry.name === picked) ?? { name: picked, summary: '' });
    };

    const back = () => {
        setViewing(null);
        setError(undefined);
        // The list is still hidden until the next frame.
        requestAnimationFrame(() => input.current?.focus());
    };

    const install = (wanted: string) => {
        setError(undefined);
        installs.install(wanted, setError);
    };

    const submit = (event: FormEvent) => {
        event.preventDefault();
        const wanted = name.trim();
        if (!wanted) return;
        view(wanted);
        if (stateOf(wanted).kind !== 'installed') install(wanted);
    };

    const navigate = (event: KeyboardEvent<HTMLInputElement>) => {
        if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
            event.preventDefault();
            setHighlighted(moveHighlight(highlighted, event.key, cards.length));
        } else if (event.key === 'Enter' && cards[highlighted]) {
            // The view it opens has the focus on Install, so a second Enter installs.
            event.preventDefault();
            view(cards[highlighted].name);
        } else if (event.key === 'Escape' && highlighted >= 0) {
            event.preventDefault();
            event.stopPropagation();
            setHighlighted(-1);
        }
    };

    return (
        <Sheet open={open} onOpenChange={(next) => !next && onClose()}>
            {/* The floating panel is inset from the right, so a full-width one would hang off a phone. */}
            <SheetContent
                side="right"
                initialFocus={input}
                className="data-[side=right]:max-w-[calc(100vw-1.5rem)] sm:data-[side=right]:max-w-[720px]"
            >
                {viewing && (
                    <InstallDetail
                        entry={viewing}
                        state={stateOf(viewing.name)}
                        runs={runs}
                        busy={installs.busy}
                        error={error}
                        onBack={back}
                        onInstall={() => install(viewing.name)}
                        onDone={onClose}
                    />
                )}
                {/* Hidden rather than unmounted, so Back returns to the same place in the list. */}
                <div className={viewing ? 'hidden' : 'contents'}>
                    <SheetHeader>
                        <SheetTitle className="pr-8">Install package</SheetTitle>
                        <SheetDescription>
                            Installs on {serverName} with {manager}.
                        </SheetDescription>
                    </SheetHeader>
                    <form onSubmit={submit} className="flex min-h-0 flex-1 flex-col">
                        <div className="flex shrink-0 flex-col gap-5 px-6 pt-6">
                            <SheetField
                                label="Package name"
                                htmlFor="package-name"
                                error={error}
                                hint="Press Enter to install an exact name. Nothing is removed to make room for it."
                            >
                                <input
                                    ref={input}
                                    id="package-name"
                                    required
                                    value={name}
                                    onChange={(event) => {
                                        setName(event.target.value);
                                        setTyped(event.target.value);
                                        setHighlighted(-1);
                                        installs.settle();
                                    }}
                                    onKeyDown={navigate}
                                    placeholder="htop"
                                    role="combobox"
                                    aria-haspopup="grid"
                                    aria-expanded={cards.length > 0}
                                    aria-controls="package-cards"
                                    aria-autocomplete="list"
                                    aria-activedescendant={cards[highlighted] ? cardId(highlighted) : undefined}
                                    enterKeyHint="go"
                                    autoComplete="off"
                                    autoCapitalize="off"
                                    spellCheck={false}
                                    className={cn(SHEET_INPUT_CLS, 'font-mono text-[13px]')}
                                />
                            </SheetField>
                            <div className="flex items-center gap-2 text-xs font-medium text-muted-foreground">
                                {heading}
                                {loading && <Loader2 aria-label="Loading packages" className="size-3 animate-spin" />}
                            </div>
                        </div>
                        {!browsing && !loading && matches.length === 0 && (
                            <p className="px-6 pt-2 text-xs text-muted-foreground">
                                No suggestions. Press Enter to install the exact name.
                            </p>
                        )}
                        <PackageCards
                            id="package-cards"
                            label={heading}
                            packages={cards}
                            stateOf={stateOf}
                            selected={name}
                            highlighted={highlighted}
                            busy={installs.busy}
                            onPick={view}
                            onInstall={(wanted) => {
                                view(wanted);
                                install(wanted);
                            }}
                            onDismiss={installs.dismiss}
                        />
                    </form>
                </div>
                <PackageRunSheet runs={runs} />
            </SheetContent>
        </Sheet>
    );
}
