import { Coffee, Heart, X } from 'lucide-react';
import { useSyncExternalStore } from 'react';
import { SPONSOR_URL } from '../lib/helpLinks';
import { BuyMeACoffeeLogo } from './BuyMeACoffeeLogo';
import { Button } from './ui/button';
import { Tooltip } from './ui/tooltip';

const DISMISSED_KEY = 'openoxide:donate-card-dismissed';
const listeners = new Set<() => void>();
// Keeps the card hidden for this visit when storage is blocked.
let dismissedThisVisit = false;

function isDismissed() {
    try {
        return dismissedThisVisit || localStorage.getItem(DISMISSED_KEY) === '1';
    } catch {
        return dismissedThisVisit;
    }
}

function dismiss() {
    dismissedThisVisit = true;
    try {
        localStorage.setItem(DISMISSED_KEY, '1');
    } catch {
        // Private browsing: the in-memory flag still applies.
    }
    listeners.forEach((listener) => listener());
}

function subscribe(listener: () => void) {
    listeners.add(listener);
    window.addEventListener('storage', listener);
    return () => {
        listeners.delete(listener);
        window.removeEventListener('storage', listener);
    };
}

export function SidebarDonateCard({ collapsed }: { collapsed?: boolean }) {
    // Hidden on the server so a dismissed card never flashes before hydration.
    const dismissed = useSyncExternalStore(subscribe, isDismissed, () => true);

    if (dismissed) {
        return null;
    }
    if (collapsed) {
        return (
            <div className="shrink-0 px-2 pb-3">
                <Tooltip content="Buy us a coffee" side="right">
                    <a
                        href={SPONSOR_URL}
                        target="_blank"
                        rel="noopener noreferrer"
                        aria-label="Buy us a coffee"
                        className="mx-auto flex size-9 items-center justify-center rounded-lg text-muted-foreground transition-colors outline-none hover:text-rose-600 focus-visible:ring-2 focus-visible:ring-ring/40 dark:hover:text-rose-400"
                    >
                        <Coffee className="size-4" strokeWidth={1.7} />
                    </a>
                </Tooltip>
            </div>
        );
    }
    return (
        <div className="shrink-0 px-3 pt-1 pb-3">
            <div className="group/support relative rounded-lg border border-sidebar-border bg-card px-3 pt-2.5 pb-3 text-card-foreground">
                <Button
                    variant="ghost"
                    size="icon-xs"
                    aria-label="Dismiss support card"
                    title="Dismiss"
                    onClick={dismiss}
                    className="absolute top-1.5 right-1.5 size-5 text-muted-foreground"
                >
                    <X aria-hidden="true" />
                </Button>
                <p className="flex items-center gap-2 pr-5 text-[13px] leading-5 font-medium">
                    <Heart
                        aria-hidden="true"
                        className="size-3.5 text-yellow-500 transition-transform duration-200 ease-out group-hover/support:scale-110 dark:text-yellow-400"
                    />
                    Support this project
                </p>
                <p className="mt-0.5 truncate text-xs text-muted-foreground">Fuel the next open source release.</p>
                <a
                    href={SPONSOR_URL}
                    target="_blank"
                    rel="noopener noreferrer"
                    aria-label="Buy me a coffee"
                    className="group/donate relative mt-2.5 flex h-8 w-full items-center justify-center overflow-hidden rounded-md bg-[#FFDD00] px-3 shadow-xs transition-all duration-200 ease-out outline-none hover:-translate-y-0.5 hover:bg-[#FFDD00]/95 hover:shadow-md focus-visible:ring-2 focus-visible:ring-ring/50 active:translate-y-0 active:scale-[0.98]"
                >
                    <span
                        aria-hidden="true"
                        className="pointer-events-none absolute inset-y-0 -left-full w-1/2 -skew-x-12 bg-linear-to-r from-transparent via-white/45 to-transparent transition-transform duration-700 ease-out group-hover/donate:translate-x-[300%]"
                    />
                    <span className="relative flex items-center justify-center transition-transform duration-200 ease-out group-hover/donate:scale-[1.03]">
                        <BuyMeACoffeeLogo />
                    </span>
                </a>
            </div>
        </div>
    );
}
