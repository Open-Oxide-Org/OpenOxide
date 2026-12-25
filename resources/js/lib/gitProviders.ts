import { usePage } from '@inertiajs/react';

/** Follows `BITBUCKET_ENABLED` on the server. */
export const useBitbucketEnabled = () => usePage<{ bitbucketEnabled?: boolean }>().props.bitbucketEnabled ?? false;
