export type TokenScope = 'read' | 'logs' | 'deploy' | 'write' | 'dangerous' | 'secrets';

export const SCOPES: { value: TokenScope; hint: string; warning?: string }[] = [
    { value: 'read', hint: 'Servers, services and deployments' },
    { value: 'logs', hint: 'Build and container logs', warning: 'Unknown secrets an app prints are not masked.' },
    { value: 'deploy', hint: 'Deploy, cancel and roll back' },
    { value: 'write', hint: 'Restart services' },
    { value: 'dangerous', hint: 'Stop services', warning: 'Can take services offline.' },
];
