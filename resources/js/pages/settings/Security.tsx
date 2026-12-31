import { Head } from '@inertiajs/react';
import { TwoFactor, type TwoFactorProps } from '../../components/account/TwoFactor';

export default function Security(props: TwoFactorProps) {
    return (
        <>
            <Head title="Security" />
            <TwoFactor {...props} />
        </>
    );
}
