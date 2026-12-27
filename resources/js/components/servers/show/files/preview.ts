/** The types the browser shows natively; it mirrors `PreviewType` on the server. */
export type PreviewKind = 'image' | 'svg' | 'audio' | 'video' | 'pdf';

const KINDS: Record<PreviewKind, RegExp> = {
    image: /\.(png|jpe?g|webp|gif|ico|avif|bmp)$/i,
    svg: /\.svg$/i,
    audio: /\.(mp3|wav|ogg|m4a|flac|aac)$/i,
    video: /\.(mp4|webm|mov)$/i,
    pdf: /\.pdf$/i,
};

const MIB = 1024 * 1024;
const LIMITS: Record<PreviewKind, number> = {
    image: 20 * MIB,
    svg: 20 * MIB,
    pdf: 25 * MIB,
    audio: 100 * MIB,
    video: 100 * MIB,
};
/** A server or container file is read whole, so the panel never sends more than its download limit. */
const HOST_LIMIT = 50 * MIB;

export const previewKind = (path: string) =>
    (Object.keys(KINDS) as PreviewKind[]).find((kind) => KINDS[kind].test(path)) ?? null;

export const previewLimit = (kind: PreviewKind, streamed: boolean) =>
    streamed ? LIMITS[kind] : Math.min(LIMITS[kind], HOST_LIMIT);
