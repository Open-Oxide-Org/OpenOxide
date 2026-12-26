import { useCallback, useLayoutEffect, useRef } from 'react';

/** A callback whose identity never changes and that always runs the latest `callback`, for memoised children. */
export function useStableCallback<A extends unknown[], R>(callback: (...args: A) => R): (...args: A) => R {
    const latest = useRef(callback);
    useLayoutEffect(() => {
        latest.current = callback;
    });
    return useCallback((...args: A) => latest.current(...args), []);
}
