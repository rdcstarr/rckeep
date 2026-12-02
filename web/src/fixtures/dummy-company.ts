import type { Company } from '@/company';

/** Obvious stand-ins for the company's details: nothing real is ever written into this repository. */
export const dummyCompany: Company = {
    name: 'Dummy Company Ltd',
    registration: 'REG-0000-DUMMY',
    taxId: 'TAX-0000-DUMMY',
    address: '1 Example Street, Example City 00000',
    contactEmail: 'contact@example.com',
};

/** The environment variables that carry a company, as the build reads them. */
export function companyEnvironment(company: Company): Record<string, string> {
    return {
        COMPANY_NAME: company.name,
        COMPANY_REGISTRATION: company.registration,
        COMPANY_TAX_ID: company.taxId,
        COMPANY_ADDRESS: company.address,
        CONTACT_EMAIL: company.contactEmail,
    };
}
