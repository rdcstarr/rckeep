import { spawnSync } from 'node:child_process';
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

/** The outcome of one `astro build` run into a folder of its own. */
export interface SiteBuild {
    outDir: string;
    status: number | null;
    output: string;
}

/** Builds the site with the given environment into a fresh folder, or into `outDir` when one is given. */
export function buildSite(
    environment: Record<string, string>,
    outDir = mkdtempSync(join(tmpdir(), 'rckeep-web-')),
): SiteBuild {
    const result = spawnSync(
        'node_modules/.bin/astro',
        ['build', '--outDir', outDir],
        { env: { ...process.env, ...environment }, encoding: 'utf8' },
    );

    return {
        outDir,
        status: result.status,
        output: `${result.stdout}${result.stderr}`,
    };
}
