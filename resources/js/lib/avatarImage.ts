/** Twice the largest size an avatar is drawn at. */
const SIDE = 160;

function asDataUrl(file: File): Promise<string> {
    return new Promise((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(reader.result as string);
        reader.onerror = () => reject(reader.error);
        reader.readAsDataURL(file);
    });
}

/** Redrawing keeps only one frame, so these are stored as they are. */
async function isAnimated(file: File): Promise<boolean> {
    const head = await file.slice(0, 64 * 1024).text();
    return (
        (file.type === 'image/png' && head.includes('acTL')) || (file.type === 'image/webp' && head.includes('ANIM'))
    );
}

/** The picked image as a data URI, cropped to the centred square `object-cover` shows and scaled down. */
export async function readAvatarImage(file: File): Promise<string> {
    if (!['image/png', 'image/jpeg', 'image/webp'].includes(file.type) || (await isAnimated(file))) {
        return asDataUrl(file);
    }
    const bitmap = await createImageBitmap(file);
    const crop = Math.min(bitmap.width, bitmap.height);
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = Math.min(SIDE, crop);
    const context = canvas.getContext('2d');
    if (!context) return asDataUrl(file);
    context.imageSmoothingQuality = 'high';
    context.drawImage(
        bitmap,
        (bitmap.width - crop) / 2,
        (bitmap.height - crop) / 2,
        crop,
        crop,
        0,
        0,
        canvas.width,
        canvas.height,
    );
    bitmap.close();
    // Browsers that cannot encode WebP answer with a PNG.
    return canvas.toDataURL('image/webp', 0.92);
}
