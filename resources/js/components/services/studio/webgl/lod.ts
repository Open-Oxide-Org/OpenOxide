/** Zoom levels of the canvas renderers. Zoom is CSS pixels per diagram unit. */
export const Tier = { Blocks: 0, Cards: 1, Names: 2, Columns: 3 } as const;
export type Tier = (typeof Tier)[keyof typeof Tier];

export const LOD = { cards: 0.11, names: 0.25, columns: 0.5 } as const;

export const tierOf = (zoom: number): Tier =>
    zoom < LOD.cards ? Tier.Blocks : zoom < LOD.names ? Tier.Cards : zoom < LOD.columns ? Tier.Names : Tier.Columns;
