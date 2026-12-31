import { Head, Link, useForm } from '@inertiajs/react';
import type { FormEvent } from 'react';
import { PasswordField, SubmitButton } from '../../components/AuthFields';
import { AuthLayout } from '../../components/AuthLayout';

export default function ConfirmPassword() {
    const { data, setData, post, processing, errors, reset } = useForm({ password: '' });

    const submit = (e: FormEvent) => {
        e.preventDefault();
        post('/confirm-password', { onError: () => reset('password') });
    };

    return (
        <>
            <Head title="Confirm password" />
            <AuthLayout
                title="Confirm your password"
                subtitle="This is a secure area. Enter your password to continue."
            >
                <form onSubmit={submit} className="space-y-3.5">
                    <PasswordField
                        id="password"
                        label="Password"
                        autoComplete="current-password"
                        value={data.password}
                        onChange={(e) => setData('password', e.target.value)}
                        placeholder="••••••••"
                        error={errors.password}
                        required
                        autoFocus
                    />
                    <SubmitButton processing={processing} idle="Confirm" busy="Confirming..." />
                    <p className="text-center text-xs">
                        <Link href="/overview" className="text-muted-foreground hover:text-foreground">
                            Cancel
                        </Link>
                    </p>
                </form>
            </AuthLayout>
        </>
    );
}
