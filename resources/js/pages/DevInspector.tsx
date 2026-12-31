import { Head } from '@inertiajs/react';
import { Pause, Play, Trash2 } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { ActionsTab } from '../components/dev/ActionsTab';
import { AgentsTab } from '../components/dev/AgentsTab';
import { api, failureText, useVisiblePoll } from '../components/dev/api';
import { DataSpansTab } from '../components/dev/DataSpansTab';
import { PubSubTab } from '../components/dev/PubSubTab';
import { QueuesTab } from '../components/dev/QueuesTab';
import { SummaryStrip } from '../components/dev/SummaryStrip';
import { TracesTab } from '../components/dev/TracesTab';
import { SectionHeader } from '../components/ListKit';
import { Button } from '../components/ui/button';
import { DotLabel } from '../components/ui/dot-label';
import { TabBar } from '../components/ui/tab-bar';
import { emptyBuffer, type Feed, mergeFeed } from '../lib/devInspector';
import { toast } from '../lib/toast';

const TABS = [
    { id: 'traces', label: 'Traces' },
    { id: 'queues', label: 'Queues' },
    { id: 'pubsub', label: 'Pub/Sub' },
    { id: 'agents', label: 'Agents' },
    { id: 'data', label: 'DB / Cache / HTTP' },
    { id: 'actions', label: 'Actions' },
] as const;
type Tab = (typeof TABS)[number]['id'];

const tabFromHash = (): Tab => TABS.find((tab) => `#${tab.id}` === window.location.hash)?.id ?? 'traces';

/** Polls rather than listening to Reverb, which it watches and would otherwise record itself through. */
export default function DevInspector() {
    const [tab, setTab] = useState<Tab>(tabFromHash);
    const [buffer, setBuffer] = useState(emptyBuffer);
    const [paused, setPaused] = useState(false);
    const [selected, setSelected] = useState<string | null>(null);
    const [error, setError] = useState<string | null>(null);
    const cursor = useRef({ epoch: 0, after: 0 });
    const tabs = useRef<HTMLDivElement>(null);

    // On a narrow screen the bar scrolls sideways and the current tab may be out of view.
    useEffect(() => {
        const bar = tabs.current;
        const current = bar?.querySelector<HTMLElement>('[aria-selected=true]');
        if (bar && current) bar.scrollLeft = current.offsetLeft - (bar.clientWidth - current.offsetWidth) / 2;
    }, [tab]);

    const refresh = useVisiblePoll(async () => {
        if (paused) return;
        try {
            const { epoch, after } = cursor.current;
            const feed = await api<Feed>(`/dev/inspector/feed?epoch=${epoch}&after=${after}`);
            cursor.current = { epoch: feed.epoch, after: feed.cursor };
            setBuffer((current) => mergeFeed(current, feed));
            setError(null);
        } catch (failure) {
            setError(failureText(failure));
        }
    }, 1000);

    const select = (next: Tab) => {
        setTab(next);
        window.history.replaceState(window.history.state, '', `#${next}`);
    };
    const openTrace = (id: string) => {
        setSelected(id);
        select('traces');
    };
    const clear = async () => {
        try {
            await api('/dev/inspector/traces', { method: 'DELETE' });
            setSelected(null);
            // The feed is not asked again while paused.
            setBuffer(emptyBuffer());
            refresh();
        } catch (failure) {
            toast.error(failureText(failure));
        }
    };

    return (
        <>
            <Head title="Inspector" />
            <div className="flex shrink-0 flex-col gap-4">
                <SectionHeader
                    title="Inspector"
                    description="Development only. Held in memory until the server restarts."
                    action={
                        <>
                            <Button
                                variant="outline"
                                size="icon"
                                className="size-8"
                                aria-label={paused ? 'Resume' : 'Pause'}
                                title={paused ? 'Resume' : 'Pause'}
                                onClick={() => setPaused(!paused)}
                            >
                                {paused ? <Play /> : <Pause />}
                            </Button>
                            <Button
                                variant="outline"
                                size="icon"
                                className="size-8"
                                aria-label="Clear"
                                title="Clear"
                                onClick={() => void clear()}
                            >
                                <Trash2 />
                            </Button>
                        </>
                    }
                >
                    <span role="status" className="mt-1 flex min-w-0 text-xs text-muted-foreground">
                        {paused ? (
                            <DotLabel tone="warning" title="Traces stand still; queues, channels and links stay live">
                                Paused
                            </DotLabel>
                        ) : error ? (
                            <DotLabel tone="danger" title={error}>
                                {error}
                            </DotLabel>
                        ) : (
                            <DotLabel tone="success">Live</DotLabel>
                        )}
                    </span>
                </SectionHeader>
                <div className="flex shrink-0 flex-wrap items-center justify-between gap-x-4 gap-y-2">
                    <div ref={tabs} className="no-scrollbar relative max-w-full overflow-x-auto rounded-lg">
                        <TabBar tabs={[...TABS]} current={tab} onSelect={select} />
                    </div>
                    <SummaryStrip traces={[...buffer.traces.values()]} />
                </div>
                {tab === 'traces' && (
                    <TracesTab
                        traces={[...buffer.traces.values()]}
                        hostSpans={buffer.spans.host_op ?? []}
                        httpSpans={buffer.spans.http ?? []}
                        cacheSpans={buffer.spans.cache ?? []}
                        selected={selected}
                        onSelect={setSelected}
                    />
                )}
                {tab === 'queues' && <QueuesTab runs={buffer.spans.job ?? []} onOpen={openTrace} />}
                {tab === 'pubsub' && <PubSubTab spans={buffer.spans.reverb ?? []} onOpen={openTrace} />}
                {tab === 'agents' && <AgentsTab spans={buffer.spans.host_op ?? []} onOpen={openTrace} />}
                {tab === 'data' && (
                    <DataSpansTab
                        db={buffer.spans.db ?? []}
                        cache={buffer.spans.cache ?? []}
                        http={buffer.spans.http ?? []}
                        onOpen={openTrace}
                    />
                )}
                {tab === 'actions' && <ActionsTab onClear={() => void clear()} />}
            </div>
        </>
    );
}
