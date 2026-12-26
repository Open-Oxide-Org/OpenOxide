import { Columns3, type LucideIcon, SquareTerminal, Table2, Workflow } from 'lucide-react';
import { createContext, type KeyboardEvent, type ReactNode, useContext, useState } from 'react';
import { createPortal } from 'react-dom';
import { cn } from '../../../lib/utils';
import { SlidingGroup } from '../../ListKit';

export type View = 'data' | 'query' | 'structure' | 'diagram';

const VIEWS: { value: View; label: string; icon: LucideIcon }[] = [
    { value: 'data', label: 'Data', icon: Table2 },
    { value: 'query', label: 'Query', icon: SquareTerminal },
    { value: 'structure', label: 'Structure', icon: Columns3 },
];
/** SQL engines declare their relations, so they alone have a diagram to draw. */
const SQL_VIEWS: typeof VIEWS = [...VIEWS, { value: 'diagram', label: 'Diagram', icon: Workflow }];

const HeaderSlot = createContext<HTMLElement | null>(null);

function ViewTabs({ views, view, onView }: { views: typeof VIEWS; view: View; onView: (view: View) => void }) {
    const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
        const index = views.findIndex(({ value }) => value === view);
        const next = {
            ArrowRight: (index + 1) % views.length,
            ArrowLeft: (index + views.length - 1) % views.length,
            Home: 0,
            End: views.length - 1,
        }[event.key];
        if (next === undefined) return;
        event.preventDefault();
        onView(views[next].value);
        event.currentTarget.querySelectorAll<HTMLElement>('[role="tab"]')[next]?.focus();
    };

    return (
        <SlidingGroup
            role="tablist"
            aria-label="Workspace view"
            activeKey={view}
            pillClassName="rounded-none border-b-2 border-foreground"
            className="order-1 flex h-9 min-w-0 flex-1 items-stretch @3xl/bar:h-auto @3xl/bar:flex-none"
            onKeyDown={onKeyDown}
        >
            {views.map(({ value, label, icon: Icon }) => (
                <button
                    key={value}
                    type="button"
                    role="tab"
                    aria-selected={view === value}
                    data-active={view === value}
                    tabIndex={view === value ? 0 : -1}
                    onClick={() => onView(value)}
                    className={cn(
                        'relative z-10 flex flex-1 cursor-pointer items-center justify-center gap-1.5 px-2.5 text-xs font-medium whitespace-nowrap transition-colors duration-150 outline-none focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset @3xl/bar:flex-none @3xl/bar:px-3',
                        view === value ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
                    )}
                >
                    <Icon aria-hidden className="size-3.5 shrink-0 @max-md/bar:hidden" />
                    {label}
                </button>
            ))}
        </SlidingGroup>
    );
}

/** The one header of the workspace; the view on screen fills its middle through `ViewToolbar`. */
export function Workspace({
    sql = false,
    view,
    onView,
    picker,
    expand,
    children,
}: {
    sql?: boolean;
    view: View;
    onView: (view: View) => void;
    picker?: ReactNode;
    expand: ReactNode;
    children: ReactNode;
}) {
    const [slot, setSlot] = useState<HTMLDivElement | null>(null);
    return (
        <>
            <div className="@container/bar shrink-0 border-b border-border/60 bg-muted/30 text-xs text-muted-foreground tabular-nums">
                <div className="flex flex-wrap items-stretch @3xl/bar:h-[35px] @3xl/bar:flex-nowrap">
                    <ViewTabs views={sql ? SQL_VIEWS : VIEWS} view={view} onView={onView} />
                    <div aria-hidden className="order-2 h-0 basis-full @3xl/bar:hidden" />
                    <div
                        ref={setSlot}
                        className="order-3 flex h-9 min-w-0 flex-1 basis-0 items-center gap-2 border-t border-border/60 px-2 @3xl/bar:order-2 @3xl/bar:h-auto @3xl/bar:border-t-0 @3xl/bar:border-l @3xl/bar:pl-3"
                    />
                    {picker && (
                        <div className="order-4 flex h-9 shrink-0 border-t border-l border-border/60 @md/bar:w-36 @3xl/bar:order-3 @3xl/bar:h-auto @3xl/bar:border-t-0 @5xl/bar:w-44">
                            {picker}
                        </div>
                    )}
                    <div className="order-1 flex w-9 shrink-0 items-center justify-center border-l border-border/60 @3xl/bar:order-4">
                        {expand}
                    </div>
                </div>
            </div>
            <HeaderSlot.Provider value={slot}>{children}</HeaderSlot.Provider>
        </>
    );
}

/** `show` is false for a view that stays mounted while hidden. */
export function ViewToolbar({
    show = true,
    children,
    actions,
}: {
    show?: boolean;
    children?: ReactNode;
    actions?: ReactNode;
}) {
    const slot = useContext(HeaderSlot);
    if (!slot || !show) return null;
    return createPortal(
        <>
            {children}
            <div className="ml-auto flex shrink-0 items-center gap-0.5 @5xl/bar:gap-1.5">{actions}</div>
        </>,
        slot,
    );
}

export const headerTitle = 'min-w-0 truncate font-mono font-medium text-foreground';
/** Second-rank facts (row count, size), dropped on a phone. */
export const headerMeta = 'shrink-0 @max-md/bar:hidden';
