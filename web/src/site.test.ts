import {
    existsSync,
    mkdtempSync,
    readFileSync,
    readdirSync,
    writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { beforeAll, describe, expect, it } from 'vitest';
import { installCommand, repository } from './config';
import { buildSite, type SiteBuild } from './fixtures/build-site';
import { companyEnvironment, dummyCompany } from './fixtures/dummy-company';

const pages = [
    'index.html',
    'privacy/index.html',
    'terms/index.html',
    '404.html',
];

let site: SiteBuild;

/** Reads one built file of a build. */
function read(build: SiteBuild, file: string): string {
    return readFileSync(join(build.outDir, file), 'utf8');
}

/** Lists every file under a folder, as paths relative to it. */
function listFiles(root: string, folder = ''): string[] {
    return readdirSync(join(root, folder), { withFileTypes: true }).flatMap(
        (entry) =>
            entry.isDirectory()
                ? listFiles(root, join(folder, entry.name))
                : [join(folder, entry.name)],
    );
}

/** Returns the visible words of a page: its markup and scripts removed. */
function textOf(html: string): string {
    return html
        .replace(/<(script|style)[\s\S]*?<\/\1>/g, ' ')
        .replace(/<[^>]+>/g, ' ')
        .replace(/&amp;/g, '&')
        .replace(/\s+/g, ' ');
}

/** Returns the code of every script of a build, the inline ones and the files, as one text per script. */
function scriptsOf(build: SiteBuild): Record<string, string> {
    const scripts: Record<string, string> = {};

    for (const file of listFiles(build.outDir)) {
        if (file.endsWith('.js')) {
            scripts[file] = read(build, file);
        } else if (file.endsWith('.html')) {
            scripts[file] = [
                ...read(build, file).matchAll(
                    /<script[^>]*>([\s\S]*?)<\/script>/g,
                ),
            ]
                .map((match) => match[1])
                .join('\n');
        }
    }

    return scripts;
}

beforeAll(() => {
    site = buildSite(companyEnvironment(dummyCompany));
}, 120_000);

describe('the build', () => {
    it('succeeds and writes the three pages, the sitemap and the head files', () => {
        expect(site.status, site.output).toBe(0);

        for (const file of [
            ...pages,
            'sitemap.xml',
            'robots.txt',
            'favicon.svg',
            'favicon.ico',
            'og-image.png',
        ]) {
            expect(existsSync(join(site.outDir, file)), file).toBe(true);
        }
    });

    it('lists the three pages in the sitemap', () => {
        const sitemap = read(site, 'sitemap.xml');

        for (const path of ['', 'privacy/', 'terms/']) {
            expect(sitemap).toContain(`<loc>https://rckeep.com/${path}</loc>`);
        }
    });
});

describe('the company is identified', () => {
    it.each(pages)(
        'shows its details, the contact and both links in the footer of %s',
        (page) => {
            const footer = /<footer[\s\S]*<\/footer>/.exec(
                read(site, page),
            )?.[0];

            expect(footer).toBeDefined();
            expect(footer).toContain(dummyCompany.name);
            expect(footer).toContain(dummyCompany.registration);
            expect(footer).toContain(dummyCompany.taxId);
            expect(footer).toContain(dummyCompany.address);
            expect(footer).toContain(`mailto:${dummyCompany.contactEmail}`);
            expect(footer).toContain('href="/privacy/"');
            expect(footer).toContain('href="/terms/"');
        },
    );

    it.each(['privacy/index.html', 'terms/index.html'])(
        'names the company and the contact in the body of %s',
        (page) => {
            const text = textOf(read(site, page));

            expect(text).toContain(dummyCompany.name);
            expect(text).toContain(dummyCompany.registration);
            expect(text).toContain(dummyCompany.contactEmail);
            expect(text).not.toContain('{{');
        },
    );

    it('says what is received from Google, why, and that nothing else is asked or kept', () => {
        const text = textOf(read(site, 'privacy/index.html'));

        expect(text).toContain('A stable identifier for your Google Account');
        expect(text).toContain('Your Google Account email address');
        expect(text).toContain(
            'requests two standard OAuth scopes and nothing else',
        );
        expect(text).toContain(
            'The identifier is stored to recognise your account',
        );
        expect(text).toContain('We keep no Google access token');
        expect(text).toContain(
            'only to create your account, to sign you in and',
        );
        expect(text).toContain(
            'passed to our mail provider only to deliver those messages',
        );
        expect(text).toContain('never sold and never used for advertising');
    });

    it('says what GitHub sends, what is kept of it, and that its token is revoked', () => {
        const text = textOf(read(site, 'privacy/index.html'));

        expect(text).toContain('6. Signing in with Google or GitHub');
        expect(text).toContain(
            'Your public GitHub profile, read only for its numeric account identifier',
        );
        expect(text).toContain(
            'read only for the one marked primary and verified',
        );
        expect(text).toContain(
            'We keep only the numeric identifier and the primary verified address',
        );
        expect(text).toContain(
            'we revoke it as soon as they are done and never store it',
        );
        expect(text).toContain(
            'only after a code we mail to it proves it is yours',
        );
        expect(text).toContain('https://github.com/settings/applications');
    });

    it.each(Object.keys(dummyCompany))(
        'stops the build, naming the detail, when %s is missing',
        (key) => {
            const variable = {
                name: 'COMPANY_NAME',
                registration: 'COMPANY_REGISTRATION',
                taxId: 'COMPANY_TAX_ID',
                address: 'COMPANY_ADDRESS',
                contactEmail: 'CONTACT_EMAIL',
            }[key] as string;
            const published = mkdtempSync(join(tmpdir(), 'rckeep-published-'));
            writeFileSync(join(published, 'index.html'), 'the published site');

            const failed = buildSite(
                { ...companyEnvironment(dummyCompany), [variable]: '' },
                published,
            );

            expect(failed.status).not.toBe(0);
            expect(failed.output).toContain(`${variable} is missing`);
            expect(readFileSync(join(published, 'index.html'), 'utf8')).toBe(
                'the published site',
            );
        },
        60_000,
    );

    it('prints a detail as plain text, never as markup or as a link', () => {
        const hostile = {
            name: 'Evil <b>Co</b> & "Sons"',
            registration: 'REG <i>1</i>',
            taxId: 'TAX https://evil.example/x',
            address: '<script>alert(1)</script> Street',
            contactEmail: dummyCompany.contactEmail,
        };
        const build = buildSite(companyEnvironment(hostile));

        expect(build.status, build.output).toBe(0);

        for (const page of pages) {
            const html = read(build, page);

            expect(html).toContain('Evil &lt;b&gt;Co&lt;/b&gt;');
            expect(html).toContain(
                '&lt;script&gt;alert(1)&lt;/script&gt; Street',
            );
            expect(html).not.toContain('<b>Co</b>');
            expect(html).not.toContain('alert(1)</script>');
            expect(html).not.toContain('href="https://evil.example');
        }
    }, 60_000);
});

describe('the landing page leads to the app', () => {
    it('shows the install command exactly as the specs write it', () => {
        expect(installCommand).toBe('curl -fsSL https://get.rckeep.com | bash');
        expect(read(site, 'index.html')).toMatch(
            /<code[^>]*id="install-command"[^>]*>curl -fsSL https:\/\/get\.rckeep\.com \| bash<\/code>/,
        );
    });

    it('copies the displayed command and says it was copied', () => {
        const html = read(site, 'index.html');
        const scripts = Object.values(scriptsOf(site)).join('\n');

        expect(html).toContain('data-copy-target="install-command"');
        expect(html).toContain('data-copied="Copied"');
        expect(html).toContain('role="status"');
        expect(scripts).toContain('navigator.clipboard.writeText');
        expect(scripts).toContain('textContent');
        expect(scripts).not.toContain('get.rckeep.com');
    });

    it('offers the disk image of the latest release and says macOS asks once', () => {
        const html = read(site, 'index.html');

        expect(html).toContain(`<a href="${repository.latestRelease}">`);
        expect(repository.latestRelease).toBe(
            'https://github.com/rdcstarr/rckeep/releases/latest',
        );
        expect(textOf(html)).toContain(
            'macOS will ask you to allow the app once.',
        );
    });

    it('says what Rckeep is, who can read the data, and what it needs', () => {
        const text = textOf(read(site, 'index.html'));

        expect(text).toContain('A cold archive only you can read.');
        expect(text).toContain('plain rclone and your recovery words');
        expect(text).toContain('Who can read your data');
        expect(text).toContain('AGPL-3.0');
        expect(text).toContain('macOS 13 or later');
        expect(text).toContain('S3-compatible storage');
    });
});

describe('the website asks nothing of the visitor', () => {
    it('loads nothing from another host', () => {
        const loaded =
            /(?:\bsrc|\bhref|\bposter|\baction)="([^"]+)"|url\(\s*['"]?([^'")]+)|@import\s+['"]?([^'";)]+)|\bsrcset="([^"]+)"/g;
        const links = /<a\s[^>]*>/g;

        for (const file of listFiles(site.outDir).filter((name) =>
            /\.(html|css|js)$/.test(name),
        )) {
            const source = read(site, file).replace(links, '');

            for (const match of source.matchAll(loaded)) {
                const reference = match.slice(1).find(Boolean) ?? '';

                if (/^(\/(?!\/)|#|data:)/.test(reference)) {
                    continue;
                }

                expect(
                    new URL(reference, 'https://rckeep.com').origin,
                    `${file}: ${reference}`,
                ).toBe('https://rckeep.com');
            }
        }
    });

    it('runs no request from a script', () => {
        const scripts = scriptsOf(site);

        // A scan of no script proves nothing: the copy script must be among them.
        expect(Object.values(scripts).join('\n')).toContain('clipboard');

        for (const [file, source] of Object.entries(scripts)) {
            expect(source, file).not.toMatch(
                /\bfetch\s*\(|XMLHttpRequest|sendBeacon|WebSocket|EventSource|https?:\/\//,
            );
        }
    });

    it('has no code that sets or reads a cookie', () => {
        for (const [file, source] of Object.entries(scriptsOf(site))) {
            expect(source, file).not.toMatch(/cookie/i);
        }
    });
});

describe('the website works in both themes, on phones and from the keyboard', () => {
    it.each(pages)(
        'follows the visitor, offers the switch and keeps the viewport open on %s',
        (page) => {
            const html = read(site, page);

            expect(html).toContain(
                '<meta name="color-scheme" content="light dark"',
            );
            expect(html).toContain(
                'name="viewport" content="width=device-width, initial-scale=1"',
            );
            expect(html).toContain('data-theme-toggle');
            expect(html).toContain('href="#main-content"');
            expect(html).toContain('<main id="main-content"');
        },
    );

    it('draws a focus ring, honours reduced motion and never hides sideways overflow', () => {
        const css = readFileSync('src/styles/app.css', 'utf8');

        expect(css).toContain(':focus-visible');
        expect(css).toContain('prefers-reduced-motion: reduce');
        expect(css).toContain('color-scheme: light dark');
        expect(css).not.toMatch(/overflow-x:\s*hidden/);
    });
});
