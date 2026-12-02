import { describe, expect, it } from 'vitest';
import { t, tList, tSections } from './index';

describe('t', () => {
    it('reads an English dotted key', () => {
        expect(t('install.copy')).toBe('Copy');
    });

    it('fails instead of rendering a missing string', () => {
        expect(() => t('hero.missing')).toThrow('en.hero.missing');
    });
});

describe('tList', () => {
    it('reads a list of strings', () => {
        expect(tList('open.requirementsList')[0]).toBe('macOS 13 or later');
    });

    it('fails instead of rendering a missing list', () => {
        expect(() => tList('hero.lineOne')).toThrow('en.hero.lineOne');
    });
});

describe('tSections', () => {
    it('reads the sections of a policy page', () => {
        expect(tSections('terms.sections')[0]?.title).toBe('The service');
    });

    it('fails instead of rendering a missing policy', () => {
        expect(() => tSections('privacy.title')).toThrow('en.privacy.title');
    });
});
