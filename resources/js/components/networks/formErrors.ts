/** The messages of an `ApiError` body that belong to one of `fields`; `null` when none does. */
export function refusedFields<F extends string>(body: unknown, fields: readonly F[]): Record<F, string> | null {
    let errors: Record<string, unknown>;
    try {
        errors =
            ((typeof body === 'string' ? JSON.parse(body) : body) as { errors?: Record<string, unknown> }).errors ?? {};
    } catch {
        return null;
    }
    const found = fields.flatMap((field) => {
        const message = [errors[field]].flat()[0];
        return typeof message === 'string' ? [[field, message] as const] : [];
    });
    return found.length ? (Object.fromEntries(found) as Record<F, string>) : null;
}
