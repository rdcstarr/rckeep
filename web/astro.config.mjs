import process from 'node:process';
import { getCompany } from './src/company.ts';

getCompany();

import { defineConfig, fontProviders } from 'astro/config';

export default defineConfig({
    site: 'https://rckeep.com',
    trailingSlash: 'always',
    build: {
        // One small stylesheet per page: inlining it removes the render-blocking request.
        inlineStylesheets: 'always',
    },
    fonts: [
        {
            provider: fontProviders.local(),
            name: 'Inter',
            cssVariable: '--font-inter',
            fallbacks: ['sans-serif'],
            options: {
                variants: [
                    {
                        src: [
                            '@fontsource-variable/inter/files/inter-latin-wght-normal.woff2',
                        ],
                        weight: '100 900',
                        style: 'normal',
                    },
                ],
            },
        },
        {
            provider: fontProviders.local(),
            name: 'Manrope',
            cssVariable: '--font-manrope',
            fallbacks: ['sans-serif'],
            options: {
                variants: [
                    {
                        src: [
                            '@fontsource/manrope/files/manrope-latin-600-normal.woff2',
                        ],
                        weight: 600,
                        style: 'normal',
                    },
                ],
            },
        },
        {
            provider: fontProviders.local(),
            name: 'Source Code Pro',
            cssVariable: '--font-source-code-pro',
            fallbacks: ['monospace'],
            options: {
                variants: [
                    {
                        src: [
                            '@fontsource/source-code-pro/files/source-code-pro-latin-400-normal.woff2',
                        ],
                        weight: 400,
                        style: 'normal',
                    },
                ],
            },
        },
    ],
    vite: {
        // A development container names its own host; outside one the dev server is local only.
        server: { allowedHosts: [process.env.DDEV_HOSTNAME ?? 'localhost'] },
    },
});
