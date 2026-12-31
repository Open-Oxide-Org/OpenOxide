import { formatUs, hitRate, repeated, slowest, type Span } from '../../lib/devInspector';
import { DotLabel } from '../ui/dot-label';
import { Td, Tr } from '../ui/table';
import { Code } from './Code';
import { Verb } from './semantic';
import { Col, Section, SpanTable, Table } from './SpanTable';
import { STATUS_TEXT, statusTone } from './traceStatus';

const queryText = (span: Span): string | undefined => span.attributes['db.query.text'];

const query = (span: Span) => {
    const sql = queryText(span);
    return sql ? <Code code={sql} language="sql" className="text-xs" /> : span.name;
};

const cacheHit = (span: Span) => {
    const hit = span.attributes['cache.hit'];
    if (hit === undefined) return '—';
    return <DotLabel tone={hit === 'true' ? 'success' : 'muted'}>{hit === 'true' ? 'Hit' : 'Miss'}</DotLabel>;
};

export function DataSpansTab({
    db,
    cache,
    http,
    onOpen,
}: {
    db: Span[];
    cache: Span[];
    http: Span[];
    onOpen: (traceId: string) => void;
}) {
    const again = repeated(db);
    const rate = hitRate(cache);

    return (
        <div className="flex shrink-0 flex-col gap-6">
            <Section title="Slowest queries" note={db.length > 0 && `of the last ${db.length}`}>
                <SpanTable
                    spans={slowest(db)}
                    label={{ title: 'Query', cell: query, hover: queryText }}
                    columns={[]}
                    bars
                    empty="No queries yet"
                    onOpen={onOpen}
                />
            </Section>
            {again.length > 0 && (
                <Section title="Most repeated">
                    <Table
                        minWidth={420}
                        head={
                            <>
                                <Col first>Query</Col>
                                <Col width={90}>Times</Col>
                                <Col width={110}>Total</Col>
                            </>
                        }
                    >
                        {again.map((group) => (
                            <Tr key={group.sql}>
                                <Td first height={40}>
                                    <span className="truncate" title={group.sql}>
                                        <Code code={group.sql} language="sql" className="text-xs" />
                                    </span>
                                </Td>
                                <Td height={40}>{group.count}×</Td>
                                <Td height={40} muted>
                                    {formatUs(group.totalUs)}
                                </Td>
                            </Tr>
                        ))}
                    </Table>
                </Section>
            )}
            <div className="grid grid-cols-1 gap-x-4 gap-y-6 xl:grid-cols-2">
                <Section title="Cache" note={rate !== null && `${rate}% hits`}>
                    <SpanTable
                        spans={slowest(cache, 15)}
                        label={{ title: 'Operation', minWidth: 120, cell: (span) => span.name }}
                        columns={[
                            { title: 'Key', width: 150, mono: true, cell: (span) => span.attributes['cache.key'] },
                            { title: 'Result', width: 80, cell: cacheHit },
                        ]}
                        empty="No cache operations yet"
                        onOpen={onOpen}
                    />
                </Section>
                <Section title="Outgoing HTTP">
                    <SpanTable
                        spans={slowest(http, 15)}
                        label={{ title: 'Method', minWidth: 110, cell: (span) => <Verb verb={span.name} http /> }}
                        columns={[
                            {
                                title: 'URL',
                                width: 160,
                                mono: true,
                                cell: (span) => span.attributes.url ?? span.attributes['url.full'],
                            },
                            {
                                title: 'Status',
                                width: 80,
                                cell: (span) => {
                                    const status = span.attributes['http.response.status_code'];
                                    return (
                                        <span className={STATUS_TEXT[statusTone(status, span.error)]}>
                                            {status ?? '—'}
                                        </span>
                                    );
                                },
                            },
                        ]}
                        empty="No outgoing requests yet"
                        onOpen={onOpen}
                    />
                </Section>
            </div>
        </div>
    );
}
