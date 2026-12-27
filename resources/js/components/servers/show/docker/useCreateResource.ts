import { useHttp } from '@inertiajs/react';
import { useState } from 'react';
import { errorMessage } from '../../../../lib/errorMessage';
import { toast } from '../../../../lib/toast';

/** The POST behind the create sheets, keeping what the server refused next to the fields. */
export function useCreateResource(url: string, onCreated: () => void) {
    const http = useHttp<Record<string, never>, { message: string }>({});
    const [errors, setErrors] = useState<Partial<Record<string, string>>>({});
    const [failure, setFailure] = useState<string | null>(null);

    const reset = () => {
        setErrors({});
        setFailure(null);
    };

    const create = (body: object) => {
        if (http.processing) return;
        reset();
        http.transform(() => body as never);
        void http
            .post(url, {
                onSuccess: (response: { message: string }) => {
                    toast.success(response.message);
                    onCreated();
                },
                onError: (fields: Record<string, unknown>) =>
                    setErrors(
                        Object.fromEntries(
                            Object.entries(fields).map(([field, messages]) => [field, String([messages].flat()[0])]),
                        ),
                    ),
                onHttpException: (response: { data: unknown }) =>
                    setFailure(errorMessage(response.data) ?? 'Nothing was created.'),
                onNetworkError: () => setFailure('The panel did not answer. Refresh to see what changed.'),
            })
            .catch(() => {});
    };

    return { create, reset, errors, failure, creating: http.processing };
}
