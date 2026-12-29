/** Where the diagram sits on screen: `screen = world * zoom + offset`, in CSS pixels. */
export interface Camera {
    x: number;
    y: number;
    zoom: number;
}

export const MIN_ZOOM = 0.03;
export const MAX_ZOOM = 2;

export const clampZoom = (zoom: number) => Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, zoom));

/** Zooms about a screen point, which stays over the same place in the diagram. */
export function zoomAt({ x, y, zoom }: Camera, factor: number, px: number, py: number): Camera {
    const next = clampZoom(zoom * factor);
    return { x: px - ((px - x) / zoom) * next, y: py - ((py - y) / zoom) * next, zoom: next };
}

export function fitRect(
    rect: { x: number; y: number; width: number; height: number },
    width: number,
    height: number,
    padding = 0.08,
    maxZoom = 1,
): Camera {
    const room = 1 - padding * 2;
    const zoom = clampZoom(Math.min((width * room) / (rect.width || 1), (height * room) / (rect.height || 1), maxZoom));
    return {
        x: width / 2 - (rect.x + rect.width / 2) * zoom,
        y: height / 2 - (rect.y + rect.height / 2) * zoom,
        zoom,
    };
}
