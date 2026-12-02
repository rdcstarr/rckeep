import type { APIRoute } from 'astro';

const paths = ['/', '/privacy/', '/terms/'];

/** Serves the three public pages to search engines. */
export const GET: APIRoute = ({ site }) => {
    const urls = paths
        .map((path) => `    <url><loc>${new URL(path, site)}</loc></url>`)
        .join('\n');

    return new Response(
        `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${urls}\n</urlset>\n`,
        { headers: { 'Content-Type': 'application/xml' } },
    );
};
