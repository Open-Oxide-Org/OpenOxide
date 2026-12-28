import { describe, expect, it } from 'vite-plus/test';
import { changedChoices, DEFAULT_APPEARANCE, randomLook, readAppearance } from './appearance';

const from = (stored: Record<string, string>) => readAppearance((key) => stored[key] ?? null);

describe('readAppearance', () => {
    it('is the default look when nothing is stored', () => {
        expect(from({})).toEqual(DEFAULT_APPEARANCE);
        expect(changedChoices(from({}))).toEqual({});
    });

    it('keeps stored choices and drops ones no longer offered', () => {
        expect(changedChoices(from({ 'theme-mode': 'light', 'theme-radius': 'xl', 'theme-palette': 'gone' }))).toEqual({
            mode: 'light',
            radius: 'xl',
        });
    });
});

describe('randomLook', () => {
    it('always changes the palette and leaves mode and typography alone', () => {
        for (let i = 0; i < 50; i++) {
            const look = randomLook(DEFAULT_APPEARANCE);
            expect(look.palette).not.toBe(DEFAULT_APPEARANCE.palette);
            expect(Object.keys(look).sort()).toEqual(['content', 'palette', 'radius']);
        }
    });
});
