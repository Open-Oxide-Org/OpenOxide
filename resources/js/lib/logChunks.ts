/** Reading a log from its end: the newest piece first, older ones as the reader scrolls back. */

export interface LogChunk {
    text: string;
    /** File positions of the first byte of `text` and of the byte after it. */
    start: number;
    offset: number;
}

export interface OlderLog {
    has: boolean;
    loading: boolean;
    load: () => void;
    /** Everything before what is shown, for copying or downloading the whole log. */
    earlier?: () => Promise<string>;
}

export function chunkUrl(url: string, query: Record<string, number>): string {
    const params = Object.entries(query)
        .map(([key, value]) => `${key}=${value}`)
        .join('&');
    return params ? `${url}${url.includes('?') ? '&' : '?'}${params}` : url;
}

export async function fetchChunk(url: string): Promise<LogChunk> {
    const response = await fetch(url, {
        headers: { Accept: 'application/json', 'X-Requested-With': 'XMLHttpRequest' },
        credentials: 'same-origin',
        cache: 'no-store',
    });
    if (!response.ok) throw new Error(`log read failed: ${response.status}`);
    return (await response.json()) as LogChunk;
}

/**
 * The text a refreshed server copy leaves on screen. When the new tail starts later than what is
 * held, the lines before it stay, so a finished run does not take away what was being read.
 */
export function mergeTail(
    held: { text: string; start: number },
    tail: { text: string; start: number },
): { text: string; start: number } {
    if (tail.start <= held.start) return tail;
    const bytes = new TextEncoder().encode(held.text);
    const gap = tail.start - held.start;
    if (gap > bytes.length) return tail;
    return { text: new TextDecoder().decode(bytes.subarray(0, gap)) + tail.text, start: held.start };
}

/** How many lines were added above those that were already shown; 0 when none were. */
export function prependedCount(previous: string[], next: string[]): number {
    if (previous.length === 0 || next.length === 0) return 0;
    // The last line may still be growing, so it is left out of the comparison.
    const size = Math.min(20, Math.max(1, previous.length - 1));
    const at = (shift: number) => {
        for (let i = 0; i < size; i++) if (next[shift + i] !== previous[i]) return false;
        return true;
    };
    for (let shift = 0; shift + size <= next.length; shift++) if (at(shift)) return shift;
    return 0;
}
