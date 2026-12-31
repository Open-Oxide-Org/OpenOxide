import { useState } from 'react';
import { formatBytes, type Span } from '../../lib/devInspector';
import { DotLabel } from '../ui/dot-label';
import { Td, Tr } from '../ui/table';
import { api, failureText, useVisiblePoll } from './api';
import { ChannelName } from './semantic';
import { Col, Empty, Section, SpanTable, Table } from './SpanTable';

interface Channels {
    channels: { name: string; subscribers: number | null }[];
    error: string | null;
}

export function PubSubTab({ spans, onOpen }: { spans: Span[]; onOpen: (traceId: string) => void }) {
    const [live, setLive] = useState<Channels | null>(null);

    useVisiblePoll(async () => {
        try {
            setLive(await api<Channels>('/dev/inspector/channels'));
        } catch (failure) {
            setLive({ channels: [], error: failureText(failure) });
        }
    }, 3000);

    return (
        <div className="flex shrink-0 flex-col gap-6">
            <Section title="Broadcasts" count={spans.length}>
                <SpanTable
                    spans={[...spans].reverse().slice(0, 100)}
                    label={{
                        title: 'Event',
                        minWidth: 200,
                        cell: (span) => (
                            <span className="font-mono text-xs font-medium">{span.attributes['openoxide.event']}</span>
                        ),
                    }}
                    columns={[
                        {
                            title: 'Channel',
                            width: 170,
                            cell: (span) => <ChannelName name={span.attributes['openoxide.channels'] ?? ''} />,
                        },
                        {
                            title: 'Size',
                            width: 80,
                            cell: (span) => (
                                <span className="text-xs tabular-nums">
                                    {formatBytes(Number(span.attributes['openoxide.bytes'] ?? 0))}
                                </span>
                            ),
                        },
                    ]}
                    empty="No broadcasts yet"
                    hint="Events the panel sends over Reverb are listed here."
                    onOpen={onOpen}
                />
            </Section>
            <Section title="Live channels" count={live?.channels.length}>
                {!live || live.channels.length === 0 ? (
                    <Empty
                        title={!live ? 'Loading…' : (live.error ?? 'No live channels')}
                        hint={live && !live.error ? 'A channel is listed while a browser subscribes to it.' : undefined}
                    />
                ) : (
                    <Table
                        minWidth={320}
                        className="max-h-96"
                        head={
                            <>
                                <Col first>Channel</Col>
                                <Col width={120}>Subscribers</Col>
                            </>
                        }
                    >
                        {live.channels.map((channel) => (
                            <Tr key={channel.name}>
                                <Td first height={40}>
                                    <DotLabel tone={channel.subscribers === 0 ? 'muted' : 'success'}>
                                        <ChannelName name={channel.name} />
                                    </DotLabel>
                                </Td>
                                <Td height={40} muted>
                                    {channel.subscribers ?? '—'}
                                </Td>
                            </Tr>
                        ))}
                    </Table>
                )}
            </Section>
        </div>
    );
}
