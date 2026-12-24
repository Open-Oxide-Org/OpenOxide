import { Head } from '@inertiajs/react';
import { useState } from 'react';
import { ApiTokens } from '../../components/account/ApiTokens';
import { HeaderCreate, SectionHeader } from '../../components/ListKit';
import { McpConnection } from '../../components/settings/McpConnection';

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
            <McpConnection />
            {/* Keeps the token list usable on short screens; the page scrolls instead of squashing it. */}
            <div className="flex min-h-80 flex-1 shrink-0 flex-col gap-6">
                <ApiTokens kind="mcp" creating={creating} onCreateClose={() => setCreating(false)} />
            </div>
        </>
    );
}
