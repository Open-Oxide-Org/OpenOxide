import { Head, Link, useForm } from '@inertiajs/react';
import { type FormEvent, useRef, useState } from 'react';
import { AuthField, AuthInput, SubmitButton } from '../../components/AuthFields';
import { AuthLayout } from '../../components/AuthLayout';
import { OtpInput } from '../../components/ui/otp-input';

export default function TwoFactorChallenge() {
    const [recovery, setRecovery] = useState(false);
    const { data, setData, post, processing, errors, reset, clearErrors } = useForm({ code: '' });
    const otp = useRef<HTMLInputElement>(null);

    const submit = (e: FormEvent) => {
        e.preventDefault();
        post('/two-factor-challenge', {
            onError: () => {
                reset('code');
                otp.current?.focus();
            },
        });
    };

    const toggle = () => {
        setRecovery(!recovery);
        reset();
        clearErrors();
    };

    return (
        <>
            <Head title="Two-factor authentication" />
            <AuthLayout
                title="Two-factor authentication"
                subtitle={
                    recovery ? 'Enter one of your recovery codes.' : 'Enter the code from your authenticator app.'
                }
            >
                <form onSubmit={submit} className="space-y-3.5">
                    <AuthField id="code" label={recovery ? 'Recovery code' : 'Authentication code'} error={errors.code}>
                        {recovery ? (
                            <AuthInput
                                id="code"
                                type="text"
                                autoComplete="off"
                                autoCapitalize="none"
                                spellCheck={false}
                                maxLength={11}
                                value={data.code}
                                onChange={(e) => setData('code', e.target.value.trim())}
                                placeholder="xxxxx-xxxxx"
                                error={errors.code}
                                required
                                autoFocus
                            />
                        ) : (
                            <OtpInput
                                ref={otp}
                                id="code"
                                label="Authentication code"
                                value={data.code}
                                onChange={(code) => setData('code', code)}
                                error={!!errors.code}
                                describedBy="code-error"
                                autoFocus
                            />
                        )}
                    </AuthField>

                    <SubmitButton processing={processing} idle="Verify" busy="Verifying..." />

                    <div className="flex items-center justify-between text-xs text-muted-foreground">
                        <button type="button" onClick={toggle} className="cursor-pointer hover:text-foreground">
                            {recovery ? 'Use an authenticator code' : 'Use a recovery code'}
                        </button>
                        <Link href="/login" className="hover:text-foreground">
                            Back to sign in
                        </Link>
                    </div>
                </form>
            </AuthLayout>
        </>
    );
}
