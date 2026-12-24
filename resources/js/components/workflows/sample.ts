import type { GraphEdge, GraphNode, WorkflowGraph } from './types';

const at = (x: number, y: number) => ({ x, y });

/** A filled-in example so an empty canvas can show what a finished workflow looks like. */
const nodes: GraphNode[] = [
    { id: 'trigger', config: { kind: 'trigger' }, position: at(400, 0) },
    {
        id: 'health_check',
        config: { kind: 'http_request', method: 'get', url: 'https://example.com/health', headers: {}, body: null },
        position: at(400, 170),
    },
    {
        id: 'is_healthy',
        config: { kind: 'condition', left: '{{steps.health_check.status}}', operator: 'equals', right: 'succeeded' },
        position: at(400, 340),
    },
    {
        id: 'ok_notice',
        config: { kind: 'notify', channel_id: null, title: 'All good', message: 'The app answered.' },
        position: at(40, 540),
    },
    {
        id: 'restart',
        config: { kind: 'service_control', service_id: 0, action: 'restart' },
        position: at(400, 540),
    },
    {
        id: 'wait',
        config: { kind: 'delay', amount: 1, unit: 'minutes' },
        position: at(400, 710),
    },
    {
        id: 'recheck',
        config: {
            kind: 'run_command',
            server_id: null,
            command: 'curl -fsS https://example.com/health',
            timeout_secs: 60,
        },
        position: at(400, 880),
    },
    {
        id: 'recovered',
        config: { kind: 'notify', channel_id: null, title: 'Recovered', message: 'The restart fixed it.' },
        position: at(120, 1090),
    },
    {
        id: 'still_down',
        config: {
            kind: 'notify',
            channel_id: null,
            title: 'Still down',
            message: 'Restarted, but it is not answering.',
        },
        position: at(500, 1090),
    },
    {
        id: 'request_failed',
        config: {
            kind: 'notify',
            channel_id: null,
            title: 'Check failed',
            message: 'The health URL could not be reached.',
        },
        position: at(780, 340),
    },
];

const edges: GraphEdge[] = [
    { source: 'trigger', target: 'health_check', port: 'next' },
    { source: 'health_check', target: 'is_healthy', port: 'next' },
    { source: 'health_check', target: 'request_failed', port: 'error' },
    { source: 'is_healthy', target: 'ok_notice', port: 'true' },
    { source: 'is_healthy', target: 'restart', port: 'false' },
    { source: 'restart', target: 'wait', port: 'next' },
    { source: 'wait', target: 'recheck', port: 'next' },
    { source: 'recheck', target: 'recovered', port: 'next' },
    { source: 'recheck', target: 'still_down', port: 'error' },
];

export const SAMPLE_GRAPH: WorkflowGraph = { nodes, edges };
