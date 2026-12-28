import { router } from '@inertiajs/react';
import { ChevronLeft, FileDiff, FilePlus, Maximize2, Minimize2, RefreshCw, X } from 'lucide-react';
import { useCallback, useEffect, useState } from 'react';
import { cn } from '../../lib/utils';
import { ConfirmDialog, SectionHeader } from '../ListKit';
import { FileTabs } from '../shared/FileTabs';
import { FileTypeIcon } from '../shared/FileTypeIcon';
import { Button } from '../ui/button';
import { DotLabel } from '../ui/dot-label';
import { TabBar } from '../ui/tab-bar';
import { PatchEditor } from './PatchEditor';
import { FileMenuButton, fileMenuAt, type FileMenuTarget, type OpenFileMenu, PatchFileMenu } from './PatchFileMenu';
import {
    folderHints,
    hasUnsavedPatches,
    nextPatchKey,
    type OpenPatch,
    openPatches,
    PATCH_CHANGE,
    type PatchDraft,
    patchDrafts,
    patchOperation,
    type PatchOriginal,
    type ServicePatchItem,
    useSourceFiles,
} from './patches';
import { type Renaming, RenameInput } from './RenameInput';
import { renamed, renameError, renameFile } from './renameFile';
import { RepoFiles } from './RepoFiles';
import type { ServiceDetail } from './types';

const STAY = { preserveScroll: true, preserveState: true, preserveUrl: true };

const ROW =
    'flex h-9 w-full shrink-0 items-center gap-2 px-3 text-left text-[13px] outline-none focus-visible:ring-1 focus-visible:ring-ring focus-visible:ring-inset lg:h-8';

type Unsaved = { path: string; deletes: boolean; original: PatchOriginal };
type Opened = { tabs: OpenPatch[]; active: number | null };

/** The tabs as they were left, minus patches that are gone and with those saved meanwhile. */
function reopened(serviceId: number, patches: ServicePatchItem[]): Opened {
    const { tabs, active } = openPatches.get(serviceId) ?? { tabs: [], active: null };
    const kept = tabs
        .filter((tab) => tab.id === null || patches.some((patch) => patch.id === tab.id))
        .map((tab) => {
            const saved = patches.find((patch) => patch.path === tab.seed);
            const id = tab.id ?? (patchDrafts.has(tab.key) ? null : (saved?.id ?? null));
            return { ...tab, id, deletes: false };
        });
    return { tabs: kept, active: kept.some((tab) => tab.key === active) ? active : (kept[0]?.key ?? null) };
}

export function PatchesTab({ service, patches }: { service: ServiceDetail; patches: ServicePatchItem[] }) {
    const [search, setSearch] = useState('');
    const [view, setView] = useState<'patches' | 'files'>('patches');
    const { listing, reload } = useSourceFiles(service.id);
    const [{ tabs, active }, setOpened] = useState(() => reopened(service.id, patches));
    /** What the unsaved tabs hold, as far as the lists around the editor show it. */
    const [unsaved, setUnsaved] = useState<Record<number, Unsaved>>(() =>
        Object.fromEntries(
            tabs.flatMap(({ key }) => {
                const draft = patchDrafts.get(key);
                if (!draft) return [];
                const { path, deletes } = draft.form;
                return [[key, { path, deletes, original: draft.original }]];
            }),
        ),
    );
    const [expanded, setExpanded] = useState(false);
    const [controls, setControls] = useState<HTMLElement | null>(null);
    const [leaving, setLeaving] = useState<{ what: string; go: () => void } | null>(null);
    const [removing, setRemoving] = useState<ServicePatchItem | null>(null);
    const [menu, setMenu] = useState<FileMenuTarget | null>(null);
    const [menuOpen, setMenuOpen] = useState(false);
    const [renamePath, setRenamePath] = useState<string | null>(null);

    const q = search.trim().toLowerCase();
    const visible = patches.filter((patch) => patch.path.toLowerCase().includes(q));
    const enabledCount = patches.filter((patch) => patch.enabled).length;

    /** `null` for a new file, which has no path until it is saved. */
    const pathOf = (tab: OpenPatch) => patches.find((patch) => patch.id === tab.id)?.path ?? tab.seed;
    const nameOf = (tab: OpenPatch) => pathOf(tab) ?? (unsaved[tab.key]?.path || tab.folder || 'New file');
    /** `null` for a repository file that is only being looked at. */
    const statusOf = (tab: OpenPatch) => {
        const patch = patches.find((patch) => patch.id === tab.id);
        const draft = unsaved[tab.key];
        const operation = draft
            ? patchOperation(draft, draft.original, listing)
            : (patch?.operation ?? (tab.seed === null ? 'create' : null));
        if (!operation) return undefined;
        const { label, tone } = PATCH_CHANGE[operation];
        return { label: patch?.enabled === false ? `${label} · Off` : label, tone };
    };
    const tabOf = (path: string) => tabs.find((tab) => pathOf(tab) === path);
    const current = tabs.find((tab) => tab.key === active);
    const openPath = current ? pathOf(current) : null;

    const select = (key: number | null) => setOpened((opened) => ({ ...opened, active: key }));
    const add = (next: Partial<OpenPatch>) => {
        const tab = { key: nextPatchKey(), id: null, seed: null, folder: '', deletes: false, ...next };
        setOpened((opened) => ({ tabs: [...opened.tabs, tab], active: tab.key }));
    };
    const onDraft = useCallback((key: number, draft: PatchDraft | null) => {
        if (draft) patchDrafts.set(key, draft);
        else patchDrafts.delete(key);
        setUnsaved((unsaved) => {
            const { [key]: before, ...others } = unsaved;
            if (!draft) return before ? others : unsaved;
            const { path, deletes } = draft.form;
            return before?.path === path && before.deletes === deletes
                ? unsaved
                : { ...others, [key]: { path, deletes, original: draft.original } };
        });
    }, []);
    /** Loads a tab anew under another key, in the same place. */
    const replace = (key: number, next: Partial<OpenPatch>, draft?: PatchDraft) => {
        const fresh = nextPatchKey();
        onDraft(key, null);
        if (draft) onDraft(fresh, draft);
        setOpened((opened) => ({
            tabs: opened.tabs.map((tab) => (tab.key === key ? { ...tab, deletes: false, ...next, key: fresh } : tab)),
            active: opened.active === key ? fresh : opened.active,
        }));
        return fresh;
    };
    const drop = (key: number) => {
        onDraft(key, null);
        setOpened(({ tabs, active }) => {
            const index = tabs.findIndex((tab) => tab.key === key);
            const rest = tabs.filter((tab) => tab.key !== key);
            const beside = rest[Math.min(index, rest.length - 1)]?.key ?? null;
            return { tabs: rest, active: active === key ? beside : active };
        });
    };
    const close = (key: number) => {
        const tab = tabs.find((tab) => tab.key === key);
        if (tab && patchDrafts.has(key)) setLeaving({ what: `${nameOf(tab)} has`, go: () => drop(key) });
        else drop(key);
    };

    const newFile = (folder = '') => {
        const blank = tabs.find((tab) => pathOf(tab) === null && tab.folder === folder && !unsaved[tab.key]);
        if (blank) select(blank.key);
        else add({ folder });
    };
    const openFile = (path: string) => {
        const tab = tabOf(path);
        if (tab) return select(tab.key);
        const patch = patches.find((patch) => patch.path === path);
        add(patch ? { id: patch.id } : { seed: path });
    };
    /** Marks the file being edited, keeping what was typed. The editor starts again from the draft. */
    const mark = (tab: OpenPatch, deletes: boolean) => {
        const draft = patchDrafts.get(tab.key);
        if (draft) select(replace(tab.key, {}, { ...draft, form: { ...draft.form, deletes } }));
    };
    const deleteFile = (path: string) => {
        const patch = patches.find((patch) => patch.path === path);
        // Nothing but the patch to delete, or nothing left to: either way the patch goes.
        if (patch && patch.operation !== 'update') return setRemoving(patch);
        const tab = tabOf(path);
        if (tab && unsaved[tab.key]) return mark(tab, true);
        if (tab) return select(replace(tab.key, { deletes: true }));
        add({ ...(patch ? { id: patch.id } : { seed: path }), deletes: true });
    };
    /** Takes back a deletion that is not saved yet, keeping the text; a saved one goes with its patch. */
    const restore = (path: string) => {
        const patch = patches.find((patch) => patch.path === path);
        if (patch?.operation === 'delete') return setRemoving(patch);
        const tab = tabOf(path);
        if (tab) mark(tab, false);
    };
    const openMenu: OpenFileMenu = (target) => {
        setMenu(target);
        setMenuOpen(true);
    };
    const renaming: Renaming | null =
        renamePath === null
            ? null
            : {
                  path: renamePath,
                  check: (name) =>
                      renameError(
                          renamePath,
                          name,
                          (to) =>
                              patches.some((patch) => patch.path === to) ||
                              !!listing?.files.some((file) => file.path === to),
                      ),
                  onRename: async (name) => {
                      const patch = patches.find((patch) => patch.path === renamePath);
                      const tab = tabOf(renamePath);
                      const id = await renameFile(service.id, patch, renamePath, renamed(renamePath, name));
                      setRenamePath(null);
                      // It was opened with the old path.
                      if (tab) replace(tab.key, { id, seed: null });
                  },
                  onClose: () => setRenamePath(null),
              };
    const menuPatch = patches.find((patch) => patch.path === menu?.path);
    const menuTab = menu ? tabOf(menu.path) : undefined;
    const menuDraft = menuTab && unsaved[menuTab.key];

    useEffect(() => {
        openPatches.set(service.id, { tabs, active });
    }, [service.id, tabs, active]);

    const hints = folderHints(tabs.map(nameOf));
    useEffect(() => {
        if (!expanded) return;
        // Capture sees an open menu or dialog before Escape closes it; the editor claims Escape by itself.
        let covered = false;
        const look = (event: KeyboardEvent) => {
            if (event.key === 'Escape') covered = !!document.querySelector('[role=menu], [role=dialog]');
        };
        const leave = (event: KeyboardEvent) => {
            if (event.key === 'Escape' && !covered && !event.defaultPrevented) setExpanded(false);
        };
        window.addEventListener('keydown', look, true);
        window.addEventListener('keydown', leave);
        return () => {
            window.removeEventListener('keydown', look, true);
            window.removeEventListener('keydown', leave);
        };
    }, [expanded]);

    useEffect(() => {
        const removeListener = router.on('before', (event) => {
            const { method, prefetch, url } = event.detail.visit;
            // Reloads of this page keep the editor as it is.
            if (method !== 'get' || prefetch || url.pathname === window.location.pathname) return;
            if (!hasUnsavedPatches(service.id)) return;
            const go = () => {
                for (const tab of openPatches.get(service.id)?.tabs ?? []) patchDrafts.delete(tab.key);
                openPatches.delete(service.id);
                router.visit(url.href);
            };
            setLeaving({ what: 'Open files have', go });
            return false;
        });
        const warn = (event: BeforeUnloadEvent) => {
            if (hasUnsavedPatches(service.id)) event.preventDefault();
        };
        window.addEventListener('beforeunload', warn);
        return () => {
            removeListener();
            window.removeEventListener('beforeunload', warn);
        };
    }, [service.id]);

    const toggle = (patch: ServicePatchItem, enabled: boolean) =>
        router.patch(`/service-patches/${patch.id}/enabled`, { enabled }, STAY);
    const remove = () => {
        if (!removing) return;
        const tab = tabs.find((tab) => tab.id === removing.id);
        if (tab) drop(tab.key);
        router.delete(`/service-patches/${removing.id}`, STAY);
    };

    const expand = (
        <Button
            variant="ghost"
            size="icon-sm"
            className="size-8 shrink-0 text-muted-foreground"
            aria-pressed={expanded}
            aria-label={expanded ? 'Restore' : 'Expand'}
            title={expanded ? 'Restore (Esc)' : 'Expand'}
            onClick={() => setExpanded(!expanded)}
        >
            {expanded ? <Minimize2 /> : <Maximize2 />}
        </Button>
    );

    return (
        <div className="flex min-h-0 w-full flex-1 flex-col gap-4">
            <div className={cn(current && 'max-lg:hidden')}>
                <SectionHeader
                    title="Patches"
                    description="Change files from your repository at deploy time, without committing them."
                />
            </div>

            <div
                className={cn(
                    'flex flex-col overflow-hidden rounded-xl border bg-card lg:flex-row',
                    expanded
                        ? 'fixed inset-2 z-40 border-border shadow-2xl sm:inset-6'
                        : 'min-h-[480px] flex-1 border-border/60',
                )}
            >
                <div
                    className={cn(
                        'flex min-h-0 w-full flex-col bg-muted/30 max-lg:flex-1 lg:w-72 lg:shrink-0 lg:border-r lg:border-border/60',
                        current && 'max-lg:hidden',
                    )}
                >
                    <div className="flex h-12 shrink-0 items-center justify-between gap-2 border-b border-border/60 px-2">
                        <TabBar
                            tabs={[
                                { id: 'patches', label: 'Patches', count: patches.length },
                                { id: 'files', label: 'Files' },
                            ]}
                            current={view}
                            onSelect={setView}
                        />
                        <div className="flex items-center">
                            {view === 'files' && (
                                <Button
                                    variant="ghost"
                                    size="icon-sm"
                                    className="text-muted-foreground"
                                    aria-label="Reload files"
                                    title="Reload files"
                                    onClick={reload}
                                >
                                    <RefreshCw className={cn(!listing && 'animate-spin')} />
                                </Button>
                            )}
                            {/* The row of tabs has it while a file is open. */}
                            {expanded && !current && expand}
                        </div>
                    </div>
                    <div className="flex shrink-0 items-center gap-1 border-b border-border/60 p-2">
                        <input
                            data-page-search
                            type="text"
                            value={search}
                            onChange={(event) => setSearch(event.target.value)}
                            placeholder={view === 'files' ? 'Search files…' : 'Filter patches…'}
                            aria-label={view === 'files' ? 'Search files' : 'Filter patches'}
                            className="h-8 min-w-0 flex-1 rounded-md border border-border/60 bg-background px-2.5 text-xs placeholder:text-muted-foreground focus:border-ring focus:outline-none"
                        />
                        <Button
                            variant="ghost"
                            size="icon-sm"
                            className="shrink-0 text-muted-foreground"
                            aria-label="New file"
                            title="New file"
                            onClick={() => newFile()}
                        >
                            <FilePlus />
                        </Button>
                    </div>
                    {/* Wide screens have these in the tabs beside the list. */}
                    {tabs
                        .filter((tab) => pathOf(tab) === null)
                        .map((tab) => (
                            <div key={tab.key} className="flex shrink-0 items-center pr-2 lg:hidden">
                                <button
                                    type="button"
                                    onClick={() => select(tab.key)}
                                    className={cn(ROW, 'min-w-0 flex-1')}
                                >
                                    <FileTypeIcon path={nameOf(tab)} />
                                    <span className="min-w-0 truncate">{nameOf(tab)}</span>
                                </button>
                                <Button
                                    variant="ghost"
                                    size="icon-xs"
                                    className="shrink-0 text-muted-foreground"
                                    aria-label={`Discard ${nameOf(tab)}`}
                                    title="Discard"
                                    onClick={() => close(tab.key)}
                                >
                                    <X />
                                </Button>
                            </div>
                        ))}
                    {view === 'files' ? (
                        <RepoFiles
                            listing={listing}
                            patches={patches}
                            search={search}
                            selected={openPath}
                            onOpen={openFile}
                            onNew={newFile}
                            onDelete={deleteFile}
                            onMenu={openMenu}
                            renaming={renaming}
                        />
                    ) : (
                        <>
                            <div className="flex min-h-0 flex-1 flex-col overflow-y-auto py-1">
                                {visible.map((patch) =>
                                    patch.path === renamePath && renaming ? (
                                        <div key={patch.id} className={cn(ROW, 'relative z-10 bg-muted pr-2')}>
                                            <RenameInput {...renaming} />
                                        </div>
                                    ) : (
                                        <PatchRow
                                            key={patch.id}
                                            patch={patch}
                                            selected={current?.id === patch.id}
                                            onOpen={() => openFile(patch.path)}
                                            onMenu={openMenu}
                                        />
                                    ),
                                )}
                                {patches.length > 0 && visible.length === 0 && (
                                    <p className="px-3 py-8 text-center text-xs text-muted-foreground">
                                        No patches match your filter.
                                    </p>
                                )}
                                {patches.length === 0 && (
                                    <p className="px-3 py-8 text-center text-xs text-muted-foreground lg:hidden">
                                        No patches yet. Pick a file under Files, or create one.
                                    </p>
                                )}
                            </div>
                            {patches.length > 0 && (
                                <p className="shrink-0 border-t border-border/60 px-3 text-[11px] leading-6 text-muted-foreground">
                                    {enabledCount} of {patches.length} enabled
                                </p>
                            )}
                        </>
                    )}
                </div>

                <div className={cn('flex min-h-0 min-w-0 flex-1 flex-col', !current && 'max-lg:hidden')}>
                    {tabs.length > 0 && (
                        <FileTabs
                            tabs={tabs.map((tab) => {
                                const path = nameOf(tab);
                                return {
                                    id: tab.key,
                                    path,
                                    label: path.slice(path.lastIndexOf('/') + 1) || 'New file',
                                    hint: hints.get(path),
                                    modified: !!unsaved[tab.key],
                                    status: statusOf(tab),
                                };
                            })}
                            active={active}
                            onSelect={select}
                            onClose={close}
                            className="h-12"
                            leading={
                                <Button
                                    variant="ghost"
                                    size="icon-sm"
                                    className="lg:hidden"
                                    aria-label="Back to patches"
                                    title="Back to patches"
                                    onClick={() => select(null)}
                                >
                                    <ChevronLeft />
                                </Button>
                            }
                            trailing={
                                <>
                                    <div ref={setControls} className="contents" />
                                    {expand}
                                </>
                            }
                        />
                    )}
                    {tabs.map((tab) => (
                        <PatchEditor
                            key={tab.key}
                            tabKey={tab.key}
                            active={tab.key === active}
                            service={service}
                            patch={patches.find((patch) => patch.id === tab.id) ?? null}
                            seed={tab.seed}
                            folder={tab.folder}
                            deletes={tab.deletes}
                            listing={listing}
                            controls={controls}
                            onDraft={onDraft}
                            onCreated={(key, id) =>
                                setOpened((opened) => ({
                                    ...opened,
                                    tabs: opened.tabs.map((tab) => (tab.key === key ? { ...tab, id } : tab)),
                                }))
                            }
                            onRemove={setRemoving}
                        />
                    ))}
                    {!current && (
                        <div className="flex min-w-0 flex-1 flex-col items-center justify-center p-8 text-center max-lg:hidden">
                            <FileDiff aria-hidden className="mb-4 size-10 text-muted-foreground/40" strokeWidth={1.5} />
                            <h3 className="text-sm font-medium text-foreground">
                                {patches.length === 0 ? 'No patches yet' : 'No patch open'}
                            </h3>
                            <p className="mt-1 max-w-xs text-xs leading-relaxed text-muted-foreground">
                                {patches.length === 0
                                    ? 'Pick a file from your repository, or create one by path, to change it before each build.'
                                    : 'Pick a patch or a repository file to view or edit it.'}
                            </p>
                        </div>
                    )}
                </div>
            </div>

            <PatchFileMenu
                target={menu}
                open={menuOpen}
                patch={menuPatch}
                deleted={menuPatch?.operation === 'delete' || !!menuDraft?.deletes}
                unsaved={!!menuDraft}
                onOpenChange={setMenuOpen}
                onNew={() => {
                    if (!menu) return;
                    newFile(menu.folder ? `${menu.path}/` : menu.path.slice(0, menu.path.lastIndexOf('/') + 1));
                }}
                onRename={() => menu && setRenamePath(menu.path)}
                onToggle={toggle}
                onDiscard={() => menuTab && close(menuTab.key)}
                onRevert={setRemoving}
                onDelete={() => menu && deleteFile(menu.path)}
                onRestore={() => menu && restore(menu.path)}
            />
            <ConfirmDialog
                open={!!leaving}
                onClose={() => setLeaving(null)}
                onConfirm={() => leaving?.go()}
                title="Discard your changes?"
                description={`${leaving?.what} unsaved changes.`}
                confirmLabel="Discard"
            />
            <ConfirmDialog
                open={!!removing}
                onClose={() => setRemoving(null)}
                onConfirm={remove}
                {...(removing ? removal(removing) : { title: '', description: '' })}
            />
        </div>
    );
}

/** What removing a patch means for its file. */
function removal({ operation, path }: ServicePatchItem) {
    if (operation === 'create') {
        return {
            title: 'Delete this file?',
            description: `Only this patch adds ${path}, so the next deploy leaves it out.`,
            confirmLabel: 'Delete',
        };
    }
    const description = `The patch is removed, and the next deploy uses the repository's own ${path}.`;
    return operation === 'delete'
        ? { title: 'Restore this file?', description, confirmLabel: 'Restore', tone: 'default' as const }
        : { title: 'Revert this file?', description, confirmLabel: 'Revert' };
}

function PatchRow({
    patch,
    selected,
    onOpen,
    onMenu,
}: {
    patch: ServicePatchItem;
    selected: boolean;
    onOpen: () => void;
    onMenu: OpenFileMenu;
}) {
    const nameAt = patch.path.lastIndexOf('/') + 1;

    return (
        <div
            onContextMenu={fileMenuAt(patch.path, false, onMenu)}
            className={cn(
                'group flex shrink-0 items-center pr-2',
                selected
                    ? 'bg-muted font-medium text-foreground'
                    : 'text-muted-foreground hover:bg-muted hover:text-foreground',
            )}
        >
            <button
                type="button"
                title={patch.path}
                aria-label={`Edit patch for ${patch.path}`}
                aria-current={selected}
                onClick={onOpen}
                className={cn(ROW, 'min-w-0 flex-1 cursor-pointer pr-1')}
            >
                <FileTypeIcon path={patch.path} />
                {/* The folder gives way first, so the file name stays readable. */}
                <span className={cn('flex min-w-0 flex-1', !patch.enabled && 'opacity-60')}>
                    <span className="min-w-0 truncate font-normal text-muted-foreground">
                        {patch.path.slice(0, nameAt)}
                    </span>
                    <span className="max-w-full shrink-0 truncate">{patch.path.slice(nameAt)}</span>
                </span>
                <DotLabel
                    tone={PATCH_CHANGE[patch.operation].tone}
                    className="shrink-0 text-[11px] font-normal text-muted-foreground"
                >
                    {PATCH_CHANGE[patch.operation].label}
                    {!patch.enabled && ' · Off'}
                </DotLabel>
            </button>
            <FileMenuButton path={patch.path} onMenu={onMenu} />
        </div>
    );
}
