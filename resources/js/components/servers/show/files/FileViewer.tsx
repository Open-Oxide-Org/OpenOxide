import { useMemo, useState } from 'react';
import { type FileEntry, type FilesApi, type FilesPlace, isFolder, isOpenable, joinPath } from './api';
import { FileEditor } from './FileEditor';
import { previewKind } from './preview';
import { type PreviewItem, QuickLook } from './QuickLook';

/** Shows the opened file: media in Quick Look, everything else (and an SVG's source) in the editor. */
export function FileViewer({
    api,
    place,
    folder,
    entries,
    path,
    onOpen,
    onSaved,
}: {
    api: FilesApi;
    place: FilesPlace;
    folder: string;
    entries: FileEntry[];
    path: string | null;
    onOpen: (path: string | null) => void;
    onSaved: () => void;
}) {
    const [source, setSource] = useState<string | null>(null);
    const items = useMemo(
        () =>
            entries.flatMap((entry): PreviewItem[] => {
                const kind = previewKind(entry.name);
                if (!kind || isFolder(entry) || !isOpenable(entry)) return [];
                return [{ path: joinPath(folder, entry.name), kind, size: entry.size, modified: entry.modified }];
            }),
        [folder, entries],
    );
    // A file just created is opened before the folder is listed again.
    const kind = path === null ? null : previewKind(path);
    const item =
        path !== null && kind && path !== source
            ? (items.find((other) => other.path === path) ?? { path, kind, size: 0, modified: 0 })
            : null;
    const close = () => {
        setSource(null);
        onOpen(null);
    };

    return (
        <>
            <QuickLook api={api} item={item} items={items} onShow={onOpen} onClose={close} onEditSource={setSource} />
            <FileEditor
                api={api}
                place={place}
                path={item ? null : path}
                onPreview={source === null ? undefined : () => setSource(null)}
                onClose={close}
                onSaved={onSaved}
            />
        </>
    );
}
