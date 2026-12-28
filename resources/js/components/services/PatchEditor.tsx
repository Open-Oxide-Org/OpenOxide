import { router } from '@inertiajs/react';
import { FileX, Loader2, Save, Undo2 } from 'lucide-react';
import { type KeyboardEvent, type ReactNode, useEffect, useState } from 'react';
import { createPortal } from 'react-dom';
import { errorMessage } from '../../lib/errorMessage';
import { cn } from '../../lib/utils';
import { PatchDiff, YamlCodeEditor } from '../lazy';
import { languageFor } from '../servers/show/files/present';
import { Button } from '../ui/button';
import { TabBar } from '../ui/tab-bar';
import { TableEmpty } from '../ui/table';
import {
    fetchPatch,
    fetchSourceFile,
    type PatchDraft,
    type PatchForm,
    type PatchOperation,
    type PatchOriginal,
    patchDrafts,
    patchOperation,
    replacedByVariables,
    type ServicePatchItem,
    type SourceFile,
    type SourceListing,
    toEditor,
} from './patches';
import { type ServiceDetail } from './types';

const VIEWS = [
    { id: 'edit', label: 'Edit' },
    { id: 'diff', label: 'Diff' },
] as const;

const BLANK: PatchOriginal = { operation: 'create', path: '', text: '' };

export function PatchEditor({
    tabKey,
    active,
    service,
    patch,
    seed,
    folder,
    deletes: opensDeleted,
    listing,
    controls,
    onDraft,
    onCreated,
    onRemove,
}: {
    tabKey: number;
    /** The others stay mounted out of sight, with their scroll position and undo history. */
    active: boolean;
    service: ServiceDetail;
    /** `null` until a new patch is first saved. */
    patch: ServicePatchItem | null;
    seed: string | null;
    /** What a new file's path starts with. */
    folder: string;
    /** Opens the file already marked for deletion. */
    deletes: boolean;
    listing: SourceListing | null;
    /** Where Edit, Diff and Save go: the row of tabs. */
    controls: HTMLElement | null;
    /** Told about unsaved changes, and with `null` once there are none. */
    onDraft: (tabKey: number, draft: PatchDraft | null) => void;
    onCreated: (tabKey: number, id: number) => void;
    /** Asks before removing the patch itself. */
    onRemove: (patch: ServicePatchItem) => void;
}) {
    const [kept] = useState(() => patchDrafts.get(tabKey));
    // A patch created here is already on screen, so only one that existed on opening is read.
    const [loadId] = useState(kept ? null : (patch?.id ?? null));
    const [loadPath] = useState(kept || patch ? null : seed);
    const [original, setOriginal] = useState<PatchOriginal | null>(
        kept?.original ?? (loadId === null && loadPath === null ? { ...BLANK, path: folder } : null),
    );
    const [form, setForm] = useState<PatchForm>(kept?.form ?? { path: folder, text: '', deletes: opensDeleted });
    const [crlf, setCrlf] = useState(kept?.crlf ?? false);
    /** The repository blob the text was written against. */
    const [base, setBase] = useState<string | null>(kept?.base ?? null);
    const [view, setView] = useState<'edit' | 'diff'>('edit');
    const [loadError, setLoadError] = useState<string | null>(kept?.loadError ?? null);
    const [errors, setErrors] = useState<Partial<Record<'file_path' | 'file_text', string>>>({});
    const [saving, setSaving] = useState(false);

    useEffect(() => {
        if (loadId === null && loadPath === null) return;
        const controller = new AbortController();
        const read = async () => {
            if (loadId !== null) {
                const { operation, file_path, file_text, base_blob } = await fetchPatch(loadId, controller.signal);
                return { operation, path: file_path, text: file_text, blob: base_blob };
            }
            const file = await fetchSourceFile(service.id, loadPath!, controller.signal);
            return { operation: 'update' as const, path: file.path, text: file.content, blob: file.blob };
        };
        read()
            .then(({ blob, ...read }) => {
                const text = toEditor(read.text);
                setCrlf(read.text.includes('\r\n'));
                setBase(blob);
                setOriginal({ ...read, text });
                setForm({ path: read.path, text, deletes: opensDeleted || read.operation === 'delete' });
            })
            .catch((failure: unknown) => {
                if (controller.signal.aborted) return;
                setLoadError(errorMessage(failure));
                if (loadPath === null) return;
                // A binary or oversized file has no text to edit, but it can be deleted.
                setOriginal({ operation: 'update', path: loadPath, text: '' });
                setForm({ path: loadPath, text: '', deletes: opensDeleted });
            });
        return () => controller.abort();
    }, [service.id, loadId, loadPath, opensDeleted]);

    const { path, text, deletes } = form;
    const operation = patchOperation(form, original ?? BLANK, listing);
    const savedDelete = original?.operation === 'delete';
    const dirty =
        original !== null &&
        (deletes !== savedDelete || path !== original.path || (!deletes && text !== original.text));
    const isNew = !patch && !seed;
    // A repository file saved as it is would only pin today's copy of it.
    const canSave = original !== null && !saving && (dirty || isNew);

    const listed = listing && !listing.unavailable ? listing : null;
    const file = listed?.files.find((file) => file.path === path);
    const samePath = original?.path === path;
    const drifted =
        operation !== 'create' &&
        samePath &&
        base !== null &&
        listed !== null &&
        (file ? file.blob !== base : !listed.truncated);

    useEffect(() => {
        onDraft(tabKey, dirty && original ? { original, form, loadError, crlf, base } : null);
    }, [onDraft, tabKey, dirty, original, form, loadError, crlf, base]);

    const edit = (change: Partial<PatchForm>) => setForm((current) => ({ ...current, ...change }));

    const ready = original !== null && (loadError === null || deletes);
    const undo = () => {
        if (deletes && !savedDelete) {
            setErrors({});
            edit({ deletes: false });
        } else if (patch) onRemove(patch);
    };

    const save = () => {
        if (!canSave) return;
        setSaving(true);
        setErrors({});
        const written = operation === 'create' ? null : (file?.blob ?? (samePath ? base : null));
        router[patch ? 'patch' : 'post'](
            patch ? `/service-patches/${patch.id}` : `/services/${service.id}/patches`,
            {
                operation,
                file_path: path,
                file_text: deletes ? null : crlf ? text.replace(/\n/g, '\r\n') : text,
                base_blob: written,
            },
            {
                preserveScroll: true,
                preserveState: true,
                preserveUrl: true,
                onSuccess: (page) => {
                    onDraft(tabKey, null);
                    const saved = page.props.patches as ServicePatchItem[];
                    // Ids only grow, so the newest patch is the one just created.
                    if (!patch) onCreated(tabKey, Math.max(...saved.map((item) => item.id)));
                    setBase(written);
                    setOriginal({ operation, path, text });
                },
                onError: setErrors,
                onFinish: () => setSaving(false),
            },
        );
    };
    const shortcut = (event: KeyboardEvent) => {
        if (event.defaultPrevented || !(event.ctrlKey || event.metaKey) || event.key.toLowerCase() !== 's') return;
        event.preventDefault();
        save();
    };

    const language = languageFor(path, text);
    /** A repository file opened but not edited yet, which is no patch. */
    const untouched = !patch && !!seed && !dirty;
    /** Whether the repository has, or may have, a file that this one differs from. */
    const comparable =
        ready &&
        !untouched &&
        !listing?.unavailable &&
        (!!file || (operation !== 'create' && (!listing || listing.truncated)));
    const shown = comparable ? view : 'edit';
    const overwritten = replacedByVariables(service, path);
    const noted = !!errors.file_path || !!errors.file_text || overwritten || drifted;
    const skipped = patch !== null && !patch.enabled;

    return (
        <section
            aria-label="Patch editor"
            onKeyDown={shortcut}
            className={cn('min-h-0 min-w-0 flex-1 flex-col', active ? 'flex' : 'hidden')}
        >
            {active &&
                controls &&
                createPortal(
                    <>
                        {comparable && <TabBar size="sm" tabs={[...VIEWS]} current={shown} onSelect={setView} />}
                        <Button
                            size="sm"
                            className="max-sm:size-8 max-sm:px-0"
                            aria-label="Save"
                            title="Save (Ctrl S)"
                            onClick={save}
                            disabled={!canSave}
                        >
                            {saving ? <Loader2 className="animate-spin" /> : <Save className="sm:hidden" />}
                            <span className="max-sm:hidden">Save</span>
                        </Button>
                    </>,
                    controls,
                )}
            {isNew && (
                <div className="flex shrink-0 items-center border-b border-border/60 px-2 py-1.5">
                    <input
                        value={path}
                        onChange={(event) => edit({ path: event.target.value })}
                        placeholder="Path, e.g. config/app.yml"
                        aria-label="File path"
                        aria-invalid={!!errors.file_path}
                        aria-describedby={errors.file_path ? 'patch-path-error' : undefined}
                        autoFocus={!kept}
                        autoComplete="off"
                        autoCapitalize="off"
                        spellCheck={false}
                        className="h-8 min-w-0 flex-1 rounded-md border border-border/60 bg-background px-2.5 font-mono text-xs placeholder:font-sans placeholder:text-muted-foreground focus:border-ring focus:outline-none aria-invalid:border-destructive"
                    />
                </div>
            )}
            {loadError && !deletes ? (
                <TableEmpty
                    className="flex-1 rounded-none! border-0! bg-transparent!"
                    title={seed ? 'Could not open this file' : 'Could not open this patch'}
                    hint={loadError}
                />
            ) : !original ? (
                <TableEmpty
                    className="appear-late flex-1 rounded-none! border-0! bg-transparent!"
                    icon={<Loader2 className="size-8 animate-spin" strokeWidth={1.5} />}
                    title={seed ? 'Reading the file…' : 'Reading the patch…'}
                />
            ) : (
                <>
                    {noted && (
                        <div className="flex shrink-0 flex-col gap-1 border-b border-border/60 px-3 py-2 lg:px-4">
                            {errors.file_path && (
                                <Note id="patch-path-error" alert>
                                    {errors.file_path}
                                </Note>
                            )}
                            {errors.file_text && <Note alert>{errors.file_text}</Note>}
                            {overwritten && (
                                <Note>When the service has variables, they replace this file on every deploy.</Note>
                            )}
                            {drifted && <Note>The repository file changed since this patch was written.</Note>}
                        </div>
                    )}
                    {shown === 'diff' ? (
                        <Changes
                            serviceId={service.id}
                            listing={listing}
                            path={path}
                            operation={operation}
                            modified={deletes ? '' : text}
                            language={language}
                        />
                    ) : deletes ? (
                        <div className="flex flex-1 flex-col items-center justify-center gap-2 p-8 text-center">
                            <FileX aria-hidden className="mb-2 size-10 text-muted-foreground/40" strokeWidth={1.5} />
                            <p className="max-w-full text-sm font-medium break-words text-foreground">
                                {path ? <span className="font-mono text-[13px] break-all">{path}</span> : 'This file'}{' '}
                                {skipped ? 'is kept while this patch is disabled' : 'is removed on the next deploy'}
                            </p>
                            <p className="max-w-sm text-xs leading-relaxed text-muted-foreground">
                                {skipped
                                    ? 'Enable it to take the file out before the build.'
                                    : 'It is taken out before the build. Your repository is not changed.'}
                                {dirty && ' Save to keep this.'}
                            </p>
                            <Button variant="outline" size="sm" className="mt-3" autoFocus={dirty} onClick={undo}>
                                <Undo2 />
                                Restore
                            </Button>
                        </div>
                    ) : (
                        <YamlCodeEditor
                            value={text}
                            onChange={(next) => edit({ text: next })}
                            onSave={save}
                            language={language}
                            lint={language === 'yaml'}
                            className="min-h-0 flex-1 [&_.cm-content]:py-2"
                            status={
                                <span className="max-sm:hidden">
                                    {skipped ? 'Skipped on deploy' : 'Applies on the next deploy'}
                                </span>
                            }
                        />
                    )}
                </>
            )}
        </section>
    );
}

/** What this patch changes in the file as the repository has it. */
function Changes({
    serviceId,
    listing,
    path,
    operation,
    modified,
    language,
}: {
    serviceId: number;
    listing: SourceListing | null;
    path: string;
    operation: PatchOperation;
    modified: string;
    language: ReturnType<typeof languageFor>;
}) {
    const file = listing?.files.find((file) => file.path === path);
    // Past the cap a file can exist without being listed, so it is asked for.
    const wanted = !!path && !!listing && !listing.unavailable && (!!file || listing.truncated);
    const repo = useRepoContent(serviceId, wanted ? path : null, file);

    const message = (title: string, hint?: string, busy = false) => (
        <TableEmpty
            className={`flex-1 rounded-none! border-0! bg-transparent! ${busy ? 'appear-late' : ''}`}
            icon={busy ? <Loader2 className="size-8 animate-spin" strokeWidth={1.5} /> : undefined}
            title={title}
            hint={hint}
        />
    );

    if (!listing) return message('Reading the repository…', undefined, true);
    if (listing.unavailable) return message('Nothing to compare with', listing.unavailable);
    if (!path) return message('Enter a path to compare');
    if (wanted && repo.error) return message('Nothing to compare with', repo.error);
    if (wanted && repo.content === null) return message('Reading the file…', undefined, true);
    const before = wanted ? toEditor(repo.content!) : '';
    if (before === modified) {
        return message(
            'No changes',
            !wanted && operation === 'delete' ? 'The repository has no file at this path.' : undefined,
        );
    }

    return <PatchDiff original={before} modified={modified} language={language} />;
}

function useRepoContent(serviceId: number, path: string | null, file: SourceFile | undefined) {
    const key = path === null ? null : `${path}\0${file?.blob ?? ''}`;
    const [read, setRead] = useState<{ key: string; content: string | null; error: string | null } | null>(null);

    useEffect(() => {
        if (key === null || path === null) return;
        const controller = new AbortController();
        fetchSourceFile(serviceId, path, controller.signal)
            .then(({ content }) => setRead({ key, content, error: null }))
            .catch((failure: unknown) => {
                if (!controller.signal.aborted) setRead({ key, content: null, error: errorMessage(failure) });
            });
        return () => controller.abort();
    }, [serviceId, path, key]);

    return read && read.key === key ? read : { content: null, error: null };
}

function Note({ id, alert = false, children }: { id?: string; alert?: boolean; children: ReactNode }) {
    return (
        <p
            id={id}
            role={alert ? 'alert' : 'status'}
            className={`text-[11px] leading-snug ${alert ? 'text-destructive' : 'text-amber-600 dark:text-amber-400'}`}
        >
            {children}
        </p>
    );
}
