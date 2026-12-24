import { Head } from '@inertiajs/react';
import { ActiveSessions } from '../../components/account/ActiveSessions';
import { SectionHeader } from '../../components/ListKit';

export default function Sessions() {
    return (
        <>
            <Head title="Sessions" />
            <SectionHeader title="Sessions" description="Devices currently signed in to your account." />
            <ActiveSessions />
        </>
    );
}
