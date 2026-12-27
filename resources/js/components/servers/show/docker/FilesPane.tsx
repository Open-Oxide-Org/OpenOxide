import { FolderX, Loader2 } from 'lucide-react';
import { createPortal } from 'react-dom';
import { TableEmpty } from '../../../ui/table';
import { FileManager } from '../FileTreeSection';
import type { FilesApi, FilesPlace } from '../files/api';
import { DrillTitle } from '../../../DrillTitle';
import { displayName } from './resourceParts';

/** One item's files, in the place of the list it was opened from. */
export function FilesPane({
    parent,
    name,
    detail,
    titleSlot,
    place,
    api,
    problem,
    active,
    onBack,
}: {
    /** The list to go back to, such as `Volumes`. */
    parent: string;
    name: string;
    detail: string;
    /** Where the page's title goes while drilled. */
    titleSlot: HTMLElement | null;
    place: FilesPlace;
    /** Null until known; must stay the same object for one `name`. */
    api: FilesApi | null;
    /** Why there will be no files. */
    problem: string | null;
    active: boolean;
    onBack: () => void;
}) {
    return (
        <div className="flex min-h-0 flex-1 flex-col">
            {titleSlot &&
                createPortal(
                    <DrillTitle
                        parents={[{ label: parent, onBack }]}
                        name={displayName(name)}
                        copy={name}
                        detail={
                            <span className="block truncate" title={name}>
                                {detail}
                            </span>
                        }
                    />,
                    titleSlot,
                )}
            {api ? (
                <FileManager key={name} api={api} place={place} active={active} />
            ) : problem ? (
                <TableEmpty
                    className="flex-1"
                    icon={<FolderX className="size-8" strokeWidth={1.5} />}
                    title="Files cannot be shown"
                    hint={problem}
                />
            ) : (
                <TableEmpty
                    className="appear-late flex-1"
                    icon={<Loader2 className="size-8 animate-spin" strokeWidth={1.5} />}
                    title="Asking the server…"
                />
            )}
        </div>
    );
}
