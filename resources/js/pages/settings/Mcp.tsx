import { Head } from '@inertiajs/react';
import { useState } from 'react';
import { ApiTokens } from '../../components/account/ApiTokens';
import { HeaderCreate, SectionHeader } from '../../components/ListKit';
import { McpEndpoint, McpSnippets } from '../../components/settings/McpConnection';

export default function Mcp() {
    const [creating, setCreating] = useState(false);

    return (
        <>
            <Head title="MCP" />
            <SectionHeader
                title="MCP"
                description="Let AI tools work with this workspace."
                action={<HeaderCreate label="New MCP token" onClick={() => setCreating(true)} />}
            />
            <div className="grid shrink-0 gap-3 lg:grid-cols-2 lg:items-start">
                <McpEndpoint />
                <McpSnippets />
            </div>
            <ApiTokens kind="mcp" creating={creating} onCreateClose={() => setCreating(false)} />
        </>
    );
}
