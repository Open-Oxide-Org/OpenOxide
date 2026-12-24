import { Head } from '@inertiajs/react';
import { useState } from 'react';
import { ApiTokens } from '../../components/account/ApiTokens';
import { HeaderCreate, SectionHeader } from '../../components/ListKit';

export default function Tokens() {
    const [creating, setCreating] = useState(false);

    return (
        <>
            <Head title="API tokens" />
            <SectionHeader
                title="API tokens"
                description="Personal tokens used to access the OpenOxide API."
                action={<HeaderCreate label="New API token" onClick={() => setCreating(true)} />}
            />
            <ApiTokens kind="api" creating={creating} onCreateClose={() => setCreating(false)} />
        </>
    );
}
