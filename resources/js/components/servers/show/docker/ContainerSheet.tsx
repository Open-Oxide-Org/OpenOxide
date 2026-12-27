import { RefreshCw } from 'lucide-react';
import { useState } from 'react';
import { cn } from '../../../../lib/utils';
import { LogViewer } from '../../../services/LogViewer';
import { Button } from '../../../ui/button';
import { useInspection } from '../../ServerSections';
import { Segments } from '../FirewallControls';
import {
    CopyJson,
    DockerSheet,
    DockerSheetHeader,
    InspectView,
    Reading,
    Unreadable,
    useInspectJson,
} from './InspectSheet';
import type { ContainerLogs, DockerContainer } from './types';

const LOG_LINES = 500;

export type ContainerSheetTab = 'logs' | 'inspect';

export interface ContainerSheetTarget {
    container: DockerContainer;
    tab: ContainerSheetTab;
}

export function ContainerSheet({
    serverId,
    target,
    onClose,
}: {
    serverId: number;
    target: ContainerSheetTarget | null;
    onClose: () => void;
}) {
    // The last target stays so the content survives the slide-out.
    const [shown, setShown] = useState(target);
    const [tab, setTab] = useState<ContainerSheetTab>('logs');
    if (target && target !== shown) {
        setShown(target);
        setTab(target.tab);
    }

    return (
        <DockerSheet open={target !== null} onClose={onClose}>
            {shown && (
                <ContainerPanel
                    key={shown.container.id}
                    url={`/servers/${serverId}/docker/containers/${encodeURIComponent(shown.container.id)}`}
                    container={shown.container}
                    tab={tab}
                    onTabChange={setTab}
                />
            )}
        </DockerSheet>
    );
}

function ContainerPanel({
    url,
    container,
    tab,
    onTabChange,
}: {
    url: string;
    container: DockerContainer;
    tab: ContainerSheetTab;
    onTabChange: (tab: ContainerSheetTab) => void;
}) {
    const inspection = useInspectJson(url);

    return (
        <>
            <DockerSheetHeader title={container.name} subtitle={container.image}>
                <Segments<ContainerSheetTab>
                    label="Container detail"
                    value={tab}
                    onChange={onTabChange}
                    className="h-7"
                    buttonClassName="px-2.5"
                    options={[
                        { value: 'logs', label: 'Logs' },
                        { value: 'inspect', label: 'Inspect' },
                    ]}
                />
                {tab === 'inspect' && <CopyJson json={inspection.json} />}
            </DockerSheetHeader>
            {tab === 'logs' ? <Logs url={`${url}/logs?tail=${LOG_LINES}`} /> : <InspectView inspection={inspection} />}
        </>
    );
}

function Logs({ url }: { url: string }) {
    const { result, loading, reload } = useInspection<ContainerLogs>(url, true);

    if (result === null) return <Reading />;
    if (result.state === 'unavailable') {
        return <Unreadable title="Logs could not be read" reason={result.reason} onRetry={reload} />;
    }

    return (
        <LogViewer
            logs={result.report.logs}
            emptyText="This container has not written anything."
            className="min-h-0 flex-1"
            actions={
                <Button
                    type="button"
                    variant="ghost"
                    size="icon-sm"
                    aria-label="Refresh logs"
                    title="Refresh logs"
                    disabled={loading}
                    onClick={reload}
                >
                    <RefreshCw className={cn(loading && 'animate-spin')} />
                </Button>
            }
        />
    );
}
