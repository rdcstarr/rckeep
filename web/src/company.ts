import { existsSync } from 'node:fs';

/** The company behind the site, as printed in every footer and in the legal pages. */
export interface Company {
    name: string;
    registration: string;
    taxId: string;
    address: string;
    contactEmail: string;
}

/** The environment variable that carries each detail of the company. */
const variables: Record<keyof Company, string> = {
    name: 'COMPANY_NAME',
    registration: 'COMPANY_REGISTRATION',
    taxId: 'COMPANY_TAX_ID',
    address: 'COMPANY_ADDRESS',
    contactEmail: 'CONTACT_EMAIL',
};

/** Reads the company from an environment and fails, naming every detail that is empty or malformed. */
export function readCompany(env: Record<string, string | undefined>): Company {
    const problems: string[] = [];
    const company = {} as Company;

    for (const [key, variable] of Object.entries(variables)) {
        const value = env[variable]?.trim() ?? '';

        if (value === '') {
            problems.push(`${variable} is missing`);
        } else if (/[\r\n]/.test(value)) {
            problems.push(`${variable} must be on one line`);
        } else if (
            variable === variables.contactEmail &&
            !/^[^\s@<>"?&#]+@[^\s@<>"?&#]+\.[^\s@<>"?&#]+$/.test(value)
        ) {
            problems.push(`${variable} is not an email address`);
        }

        company[key as keyof Company] = value;
    }

    if (problems.length > 0) {
        throw new Error(
            `The company's details are incomplete: ${problems.join('; ')}. Set them in web/.env (see web/.env.example) or in the environment.`,
        );
    }

    return company;
}

let loaded: Company | undefined;

/**
 * Returns the company from the environment, reading `.env` first when there is one.
 * A variable already set in the environment wins over the file. Called by the Astro
 * configuration so a missing detail stops the build before it touches the output folder.
 */
export function getCompany(): Company {
    if (!loaded) {
        if (existsSync('.env')) {
            process.loadEnvFile('.env');
        }

        loaded = readCompany(process.env);
    }

    return loaded;
}
