import { RotateCcw, Shuffle } from 'lucide-react';
import { type ReactNode, useId } from 'react';
import {
    type Appearance,
    changedChoices,
    CONTENTS,
    DEFAULT_APPEARANCE,
    FONTS,
    HEADING_FONTS,
    MODES,
    PALETTES,
    RADII,
    randomLook,
    setAppearance,
    useAppearance,
} from '../lib/appearance';
import { Button } from './ui/button';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from './ui/select';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from './ui/sheet';

export function AppearanceSheet({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
    const appearance = useAppearance();
    const untouched = Object.keys(changedChoices(appearance)).length === 0;

    return (
        <Sheet open={open} onOpenChange={onOpenChange}>
            {/* A light scrim: the page behind is the preview. */}
            <SheetContent
                side="right"
                overlayClassName="bg-black/20 supports-backdrop-filter:backdrop-blur-none"
                className="p-0 data-[side=right]:max-w-[calc(100%-1.5rem)] sm:data-[side=right]:w-[420px] sm:data-[side=right]:max-w-[calc(100vw-1.5rem)]"
            >
                <SheetHeader className="shrink-0 border-border/60 px-5 py-4 pr-14 sm:px-6 sm:pr-14">
                    <SheetTitle>Appearance</SheetTitle>
                    <SheetDescription className="text-xs">Adjust the look and feel of the dashboard.</SheetDescription>
                </SheetHeader>

                <div className="min-h-0 flex-1 space-y-8 overflow-y-auto px-5 py-5 sm:px-6">
                    <Section title="Colors">
                        <Segmented name="mode" label="Mode" options={MODES} current={appearance.mode} />
                        <Dropdown name="palette" label="Theme" options={PALETTES} current={appearance.palette} />
                    </Section>
                    <Section title="Typography">
                        <Dropdown name="font" label="Font" options={FONTS} current={appearance.font} />
                        <Dropdown
                            name="heading"
                            label="Display font"
                            options={HEADING_FONTS}
                            current={appearance.heading}
                        />
                    </Section>
                    <Section title="Layout">
                        <Segmented name="radius" label="Radius" options={RADII} current={appearance.radius} />
                        <Segmented name="content" label="Content" options={CONTENTS} current={appearance.content} />
                    </Section>
                </div>

                <SheetFooter className="shrink-0 justify-between border-border/60 bg-transparent px-5 py-3 sm:px-6">
                    <Button
                        variant="ghost"
                        size="sm"
                        disabled={untouched}
                        focusableWhenDisabled
                        onClick={() => setAppearance(DEFAULT_APPEARANCE)}
                        className="-ml-3 text-muted-foreground data-disabled:pointer-events-none data-disabled:opacity-50"
                    >
                        <RotateCcw />
                        Reset to default
                    </Button>
                    <Button
                        variant="secondary"
                        size="sm"
                        onClick={() => setAppearance(randomLook(appearance))}
                        className="bg-foreground/8 hover:bg-foreground/12"
                    >
                        <Shuffle />
                        Random
                    </Button>
                </SheetFooter>
            </SheetContent>
        </Sheet>
    );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
    return (
        <section className="space-y-3">
            <h3 className="text-xs font-medium text-muted-foreground">{title}</h3>
            {children}
        </section>
    );
}

function Row({ id, label, children }: { id: string; label: string; children: ReactNode }) {
    return (
        <div className="flex min-h-8 items-start gap-2 sm:gap-3">
            <span id={id} className="w-20 shrink-0 text-[13px] leading-8">
                {label}
            </span>
            <div className="min-w-0 flex-1">{children}</div>
        </div>
    );
}

type Choice<K extends keyof Appearance> = { id: Appearance[K]; name: string };

function Segmented<K extends keyof Appearance>({
    name,
    label,
    options,
    current,
}: {
    name: K;
    label: string;
    options: readonly Choice<K>[];
    current: Appearance[K];
}) {
    const labelId = useId();
    const index = options.findIndex(({ id }) => id === current);

    return (
        <Row id={labelId} label={label}>
            <div role="radiogroup" aria-labelledby={labelId} className="rounded-md bg-foreground/5 p-0.5">
                <div className="relative flex">
                    <span
                        aria-hidden
                        className="pointer-events-none absolute inset-y-0 left-0 rounded-sm bg-background shadow-xs ring-1 ring-foreground/8 transition-transform duration-250 ease-[cubic-bezier(0.32,0.72,0,1)] motion-reduce:transition-none dark:bg-foreground/12 dark:ring-0"
                        style={{ width: `${100 / options.length}%`, transform: `translateX(${index * 100}%)` }}
                    />
                    {options.map(({ id, name: optionName }) => (
                        <label
                            key={id}
                            className="relative flex h-7 min-w-0 flex-1 cursor-pointer items-center justify-center rounded-sm text-xs text-muted-foreground transition-colors hover:text-foreground has-checked:font-medium has-checked:text-foreground has-focus-visible:ring-2 has-focus-visible:ring-ring/50"
                        >
                            <input
                                type="radio"
                                name={labelId}
                                checked={id === current}
                                onChange={() => setAppearance({ [name]: id })}
                                className="sr-only"
                            />
                            {optionName}
                        </label>
                    ))}
                </div>
            </div>
        </Row>
    );
}

function Dropdown<K extends keyof Appearance>({
    name,
    label,
    options,
    current,
}: {
    name: K;
    label: string;
    options: readonly (Choice<K> & { family?: string; accent?: string })[];
    current: Appearance[K];
}) {
    const labelId = useId();

    return (
        <Row id={labelId} label={label}>
            <Select value={current} onValueChange={(id) => id && setAppearance({ [name]: id })}>
                <SelectTrigger
                    aria-label={label}
                    className="h-8 border-transparent bg-foreground/5 shadow-none hover:bg-foreground/8"
                    style={{ fontFamily: options.find(({ id }) => id === current)?.family }}
                >
                    <SelectValue className="truncate" />
                </SelectTrigger>
                <SelectContent>
                    {options.map(({ id, name: optionName, family, accent }) => (
                        <SelectItem key={id} value={id} style={{ fontFamily: family }}>
                            <span className="flex items-center gap-2.5">
                                {accent && (
                                    <span
                                        aria-hidden
                                        className="size-3.5 shrink-0 rounded-full inset-ring inset-ring-foreground/20"
                                        style={{ background: accent }}
                                    />
                                )}
                                {optionName}
                            </span>
                        </SelectItem>
                    ))}
                </SelectContent>
            </Select>
        </Row>
    );
}
