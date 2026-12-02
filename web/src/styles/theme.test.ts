import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';

const css = readFileSync('src/styles/app.css', 'utf8');

describe('the theme', () => {
    it('wears the pine of the logo as its accent', () => {
        expect(css).toContain('--primary-hue: 159');
    });

    it('names the three typefaces the theme names', () => {
        const config = readFileSync('astro.config.mjs', 'utf8');

        expect(config).toContain("name: 'Inter'");
        expect(config).toContain("name: 'Manrope'");
        expect(config).toContain("name: 'Source Code Pro'");
        expect(css).toContain('--font-body: var(--font-inter)');
        expect(css).toContain('--font-heading: var(--font-manrope)');
        expect(css).toContain('--font-label: var(--font-source-code-pro)');
    });
});
