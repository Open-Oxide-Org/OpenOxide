import { BrushCleaning, RefreshCw } from 'lucide-react';
import { type ReactNode, useState } from 'react';
import { createPortal } from 'react-dom';
import { cn } from '../../../../lib/utils';
import type { LiveContainer } from '../../../shared/liveContainers';
import { Button } from '../../../ui/button';
import type { ServerApplication } from '../../ServerSections';
import { ContainersSection } from '../ContainersSection';
import { Segments } from '../FirewallControls';
import { ContainersTable } from './ContainersTable';
import { ImagesTable } from './ImagesTable';
import { NetworksTable } from './NetworksTable';
import { SwarmTab } from './SwarmTab';
import type { DockerView } from './types';
import { useDrill } from './useDrill';
import { VolumesTable } from './VolumesTable';

export interface DockerServer {
    id: number;
    name: string;
    host: string;
    port: number;
    username: string;
}

export interface DockerHeader {
    loading?: boolean;
    onRefresh?: () => void;
    /** The segment's own primary button, such as Pull image. */
    primary?: ReactNode;
}

/** What every segment is handed. */
export interface DockerViewProps {
    server: DockerServer;
    /** This segment is the one on screen. */
    active: boolean;
    /** The Docker tab is open, so the list is worth having before its segment is picked. */
    preload: boolean;
    /** Puts the segment's search and filters after the switch, and its bulk actions on the right. */
    toolbar: (filters: ReactNode, actions?: ReactNode) => ReactNode;
    /** Puts Refresh, Cleanup and the primary button into the page header. */
    header: (actions: DockerHeader) => ReactNode;
    titleSlot: HTMLElement | null;
    /** The item whose files take the list's place. */
    drilled: string | null;
    onDrill: (id: string) => void;
    onBack: () => void;
}

const VIEW_LABELS: { value: DockerView; label: string }[] = [
    { value: 'containers', label: 'Containers' },
    { value: 'images', label: 'Images' },
    { value: 'volumes', label: 'Volumes' },
    { value: 'networks', label: 'Networks' },
    { value: 'swarm', label: 'Swarm' },
];

export function DockerSection({
    server,
    active,
    canAdminister,
    view,
    onViewChange,
    headerSlot,
    titleSlot,
    onCleanup,
    containers,
    applications,
}: {
    server: DockerServer;
    active: boolean;
    canAdminister: boolean;
    view: DockerView;
    onViewChange: (view: DockerView) => void;
    headerSlot: HTMLElement | null;
    titleSlot: HTMLElement | null;
    onCleanup: () => void;
    /** The panel's live containers, all a member gets to see. */
    containers: LiveContainer[] | null;
    applications: ServerApplication[];
}) {
    const [filterSlot, setFilterSlot] = useState<HTMLElement | null>(null);
    const [actionSlot, setActionSlot] = useState<HTMLElement | null>(null);

    const { drilled, open, back } = useDrill(view, active);

    if (!canAdminister) return <ContainersSection containers={containers} applications={applications} />;

    /** Every segment stays mounted, so only the one on screen fills the shared toolbar and header. */
    const segment = (name: DockerView, Segment: (props: DockerViewProps) => ReactNode) => {
        const shown = view === name;
        const toolbar = (filters: ReactNode, actions?: ReactNode) =>
            shown && (
                <>
                    {filterSlot && createPortal(filters, filterSlot)}
                    {actionSlot && createPortal(actions, actionSlot)}
                </>
            );
        const header = ({ loading = false, onRefresh, primary }: DockerHeader) =>
            shown &&
            headerSlot &&
            drilled === null &&
            createPortal(
                <>
                    {onRefresh && (
                        <Button
                            type="button"
                            variant="outline"
                            size="icon"
                            aria-label="Refresh"
                            title="Refresh"
                            disabled={loading}
                            onClick={onRefresh}
                        >
                            <RefreshCw className={cn('size-4', loading && 'animate-spin')} />
                        </Button>
                    )}
                    <Button
                        type="button"
                        variant="outline"
                        size="icon"
                        aria-label="Docker Cleanup"
                        title="Docker Cleanup"
                        onClick={onCleanup}
                    >
                        <BrushCleaning className="size-4" />
                    </Button>
                    {primary}
                </>,
                headerSlot,
            );

        return (
            <div className={shown ? 'contents' : 'hidden'}>
                <Segment
                    server={server}
                    active={active && shown}
                    preload={active}
                    toolbar={toolbar}
                    header={header}
                    titleSlot={titleSlot}
                    drilled={shown ? drilled : null}
                    onDrill={open}
                    onBack={back}
                />
            </div>
        );
    };

    return (
        // The negative margin leaves room for focus rings.
        <div className="-m-1 flex min-h-0 flex-1 flex-col gap-3 p-1">
            {/* Outlives the segments, so the switch's pill can slide from one to the next. */}
            <div
                className={cn(
                    'flex w-full shrink-0 flex-col items-stretch gap-2 sm:flex-row sm:items-center',
                    drilled !== null && 'hidden',
                )}
            >
                <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
                    <Segments<DockerView>
                        label="Docker resource"
                        value={view}
                        onChange={onViewChange}
                        className="h-8 max-w-full overflow-x-auto"
                        buttonClassName="px-1.5 sm:px-3"
                        options={VIEW_LABELS}
                    />
                    <div ref={setFilterSlot} className="contents" />
                </div>
                <div ref={setActionSlot} className="flex shrink-0 flex-wrap items-center gap-2 empty:hidden" />
            </div>
            {segment('containers', ContainersTable)}
            {segment('images', ImagesTable)}
            {segment('volumes', VolumesTable)}
            {segment('networks', NetworksTable)}
            {segment('swarm', SwarmTab)}
        </div>
    );
}
