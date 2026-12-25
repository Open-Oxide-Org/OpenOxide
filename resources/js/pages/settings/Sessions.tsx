import { Head } from '@inertiajs/react';
import { ActiveSessions } from '../../components/account/ActiveSessions';

export default function Sessions() {
    return (
        <>
            <Head title="Sessions" />
            <ActiveSessions />
        </>
    );
}
