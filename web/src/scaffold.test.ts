import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';

describe('the check gate', () => {
    // `astro build` runs first and alone catches a route file that is not a page, which the other
    // four tools all miss. It is the only step that generates the site the others check around.
    it('runs all five tools, build first', () => {
        const pkg = JSON.parse(readFileSync('package.json', 'utf8'));

        expect(pkg.scripts.check.indexOf('astro build')).toBe(0);
        expect(pkg.scripts.check).toContain('astro check');
        expect(pkg.scripts.check).toContain('eslint');
        expect(pkg.scripts.check).toContain('prettier');
        expect(pkg.scripts.check).toContain('vitest run');
    });

    it('pins the runtime to Node 24 and the framework to Astro 7', () => {
        const pkg = JSON.parse(readFileSync('package.json', 'utf8'));

        expect(pkg.engines.node).toBe('>=24');
        expect(pkg.dependencies.astro).toMatch(/^\^7\./);
    });
});
