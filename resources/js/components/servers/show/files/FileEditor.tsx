import { Download, Eye, FileText, Loader2, Lock, X } from 'lucide-react';
import { type KeyboardEvent, type Ref, useEffect, useImperativeHandle, useRef, useState } from 'react';
import { useRetained } from '../../../../hooks/useRetained';
import { toast } from '../../../../lib/toast';
import { ConfirmDialog } from '../../../ListKit';
import { YamlCodeEditor } from '../../../lazy';
import { Button } from '../../../ui/button';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '../../../ui/sheet';
import { TableEmpty } from '../../../ui/table';
import { baseName, type FileContents, FileRequestError, type FilesApi, type FilesPlace } from './api';
import { DownloadOnly } from './FilePreview';
import { formatModified, formatSize, languageFor } from './present';

/** CodeMirror works in `\n`; a CRLF file is turned back on save. */
const toEditor = (text: string) => text.replace(/\r\n?/g, '\n');

interface EditorHandle {
    close: () => void;
    save: () => void;
}

/** Open while `path` names a file. Stays mounted, so the panel slides both ways. */
export function FileEditor({ path, onClose, ...rest }: Omit<EditorProps, 'path'> & { path: string | null }) {
    const shown = useRetained(path);
    const editor = useRef<EditorHandle>(null);
    const panel = useRef<HTMLDivElement>(null);
    const shortcut = (event: KeyboardEvent) => {
        if (event.defaultPrevented || !(event.ctrlKey || event.metaKey) || event.key.toLowerCase() !== 's') return;
        event.preventDefault();
        editor.current?.save();
    };

    return (
        <Sheet open={path !== null} onOpenChange={(open) => !open && editor.current?.close()}>
            <SheetContent
                ref={panel}
                // Otherwise the first header button takes focus and pops its tooltip.
                initialFocus={panel}
                side="right"
                showCloseButton={false}
                onKeyDown={shortcut}
                className="overflow-hidden bg-card outline-none data-[side=right]:h-[calc(100dvh-1.5rem)] data-[side=right]:w-[calc(100%-1.5rem)] sm:data-[side=right]:max-w-4xl"
            >
                {shown !== null && <Editor key={shown} ref={editor} path={shown} onClose={onClose} {...rest} />}
            </SheetContent>
        </Sheet>
    );
}

interface EditorProps {
    api: FilesApi;
    place: FilesPlace;
    path: string;
    onClose: () => void;
    onSaved: () => void;
    /** Back to the picture, for a file opened here from its preview. */
    onPreview?: () => void;
}

function Editor({ ref, api, place, path, onClose, onSaved, onPreview }: EditorProps & { ref: Ref<EditorHandle> }) {
    const [file, setFile] = useState<FileContents | null>(null);
    const [error, setError] = useState<string | null>(null);
    const [original, setOriginal] = useState('');
    const [draft, setDraft] = useState('');
    const [saving, setSaving] = useState(false);
    const [conflict, setConflict] = useState(false);
    const [discarding, setDiscarding] = useState<'close' | 'reload' | 'preview' | null>(null);
    const [revision, setRevision] = useState(0);
    const busy = useRef(false);

    useEffect(() => {
        let current = true;
        api.read(path).then(
            (loaded) => {
                if (!current) return;
                const text = toEditor(loaded.text ?? '');
                setFile(loaded);
                setOriginal(text);
                setDraft(text);
                setConflict(false);
            },
            (failure: Error) => current && setError(failure.message),
        );
        return () => {
            current = false;
        };
    }, [api, path, revision]);

    const dirty = draft !== original;
    const readOnly = !file || file.binary || file.sha256 === null;
    const crlf = file?.text?.includes('\r\n') ?? false;
    const mixedEndings = crlf && /(^|[^\r])\n/.test(file?.text ?? '');

    const save = async (overwrite = false) => {
        if (!file || readOnly || busy.current || (!dirty && !overwrite)) return;
        busy.current = true;
        setSaving(true);
        const saved = draft;
        try {
            const expected = overwrite ? (await api.read(file.path)).sha256 : file.sha256;
            if (expected === null) throw new FileRequestError('The file can no longer be edited here.', 422);
            const { sha256 } = await api.save(file.path, crlf ? saved.replace(/\n/g, '\r\n') : saved, expected);
            setFile({ ...file, sha256 });
            setOriginal(saved);
            setConflict(false);
            const hint = place === 'bucket' ? '' : ' Restart a service that reads it to apply the change.';
            toast.success(`Saved ${baseName(file.path)}.${hint}`);
            onSaved();
        } catch (failure) {
            if (failure instanceof FileRequestError && failure.status === 409) setConflict(true);
            else toast.error((failure as Error).message);
        } finally {
            busy.current = false;
            setSaving(false);
        }
    };

    const reload = () => {
        setFile(null);
        setError(null);
        setRevision((value) => value + 1);
    };
    const download = () =>
        void api.download(file?.path ?? path).catch((failure: Error) => toast.error(failure.message));
    const close = () => (dirty ? setDiscarding('close') : onClose());
    useImperativeHandle(ref, () => ({ close, save: () => void save() }));

    const name = baseName(path);
    const editing = !!file && !file.binary;
    const meta = file && [formatSize(file.size), file.mode, formatModified(file.modified)].filter(Boolean).join(' · ');
    const strip = 'border-b border-border/60 px-4 py-1.5 text-xs text-muted-foreground';

    return (
        <>
            <SheetHeader className="flex-row items-center gap-2.5 border-border/60 py-2.5 pr-2 pl-4">
                <FileText aria-hidden className="size-4 shrink-0 text-muted-foreground" strokeWidth={1.75} />
                <div className="min-w-0 flex-1">
                    <SheetTitle className="flex min-w-0 items-center gap-2 text-sm leading-5">
                        <span className="truncate">{name}</span>
                        {dirty && (
                            <span title="Unsaved changes" className="size-2 shrink-0 rounded-full bg-foreground">
                                <span className="sr-only">Unsaved changes</span>
                            </span>
                        )}
                        {editing && readOnly && (
                            <span className="flex shrink-0 items-center gap-1 rounded-md border border-border/70 px-1.5 text-[10px] leading-4 font-medium text-muted-foreground">
                                <Lock aria-hidden className="size-2.5" />
                                Read only
                            </span>
                        )}
                    </SheetTitle>
                    <SheetDescription
                        title={file?.path ?? path}
                        className="truncate font-mono text-[11px] leading-4 tabular-nums"
                    >
                        {[file?.path ?? path, meta].filter(Boolean).join(' · ')}
                    </SheetDescription>
                </div>
                <div className="flex shrink-0 items-center gap-0.5">
                    <Button variant="ghost" size="icon-sm" aria-label="Download" title="Download" onClick={download}>
                        <Download />
                    </Button>
                    {onPreview && (
                        <Button
                            variant="ghost"
                            size="icon-sm"
                            aria-label="Preview"
                            title="Preview"
                            onClick={() => (dirty ? setDiscarding('preview') : onPreview())}
                        >
                            <Eye />
                        </Button>
                    )}
                    {!readOnly && dirty && (
                        <Button
                            size="sm"
                            className="mx-1"
                            title="Save (Ctrl S)"
                            onClick={() => void save()}
                            disabled={saving}
                        >
                            {saving && <Loader2 className="animate-spin" />}
                            Save
                        </Button>
                    )}
                    <Button variant="ghost" size="icon-sm" aria-label="Close" title="Close (Esc)" onClick={close}>
                        <X />
                    </Button>
                </div>
            </SheetHeader>
            <div className="flex min-h-0 flex-1 flex-col">
                {editing && file.truncated && (
                    <p className={strip}>
                        Only the first 512 KiB are shown, read only. Download the file to see all of it.
                    </p>
                )}
                {editing && mixedEndings && (
                    <p className={strip}>This file mixes line endings. Saving writes CRLF on every line.</p>
                )}
                {conflict && (
                    <div role="alert" className={`flex flex-wrap items-center gap-2 bg-muted/40 ${strip}`}>
                        <span className="min-w-0 flex-1 text-foreground">
                            This file changed on the {place} since you opened it.
                        </span>
                        <Button variant="outline" size="xs" onClick={() => setDiscarding('reload')}>
                            Reload
                        </Button>
                        <Button variant="destructive" size="xs" onClick={() => void save(true)}>
                            Overwrite
                        </Button>
                    </div>
                )}
                {error ? (
                    <TableEmpty
                        className="flex-1 rounded-none! border-0! bg-transparent!"
                        title="Could not open this file"
                        hint={error}
                    />
                ) : !file ? (
                    <TableEmpty
                        className="appear-late flex-1 rounded-none! border-0! bg-transparent!"
                        icon={<Loader2 className="size-8 animate-spin" strokeWidth={1.5} />}
                        title="Reading the file…"
                    />
                ) : editing ? (
                    <YamlCodeEditor
                        key={`${file.path}:${revision}`}
                        value={draft}
                        onChange={setDraft}
                        onSave={() => void save()}
                        readOnly={readOnly}
                        language={languageFor(file.path, draft)}
                        lint={false}
                        className="min-h-0 flex-1 [&_.cm-content]:py-2"
                    />
                ) : (
                    <DownloadOnly
                        name={name}
                        size={file.size}
                        hint="This type of file cannot be shown here. Download it instead."
                        onDownload={download}
                    />
                )}
            </div>
            <ConfirmDialog
                open={discarding !== null}
                onClose={() => setDiscarding(null)}
                onConfirm={
                    discarding === 'reload' ? reload : discarding === 'preview' ? (onPreview ?? onClose) : onClose
                }
                title="Discard your changes?"
                description={`What you typed has not been saved to the ${place}.`}
                confirmLabel="Discard"
            />
        </>
    );
}
