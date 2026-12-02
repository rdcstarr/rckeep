import { describe, expect, it } from 'vitest';
import { readCompany } from './company';
import { companyEnvironment, dummyCompany } from './fixtures/dummy-company';

describe('readCompany', () => {
    it('reads the five details from the environment', () => {
        expect(readCompany(companyEnvironment(dummyCompany))).toEqual(
            dummyCompany,
        );
    });

    it('trims what it reads', () => {
        const environment = companyEnvironment(dummyCompany);
        environment.COMPANY_NAME = `  ${dummyCompany.name}\t`;

        expect(readCompany(environment).name).toBe(dummyCompany.name);
    });

    it.each([
        'COMPANY_NAME',
        'COMPANY_REGISTRATION',
        'COMPANY_TAX_ID',
        'COMPANY_ADDRESS',
        'CONTACT_EMAIL',
    ])('names %s when it is absent or blank', (variable) => {
        const absent = companyEnvironment(dummyCompany);
        delete absent[variable];

        expect(() => readCompany(absent)).toThrow(`${variable} is missing`);
        expect(() => readCompany({ ...absent, [variable]: '   ' })).toThrow(
            `${variable} is missing`,
        );
    });

    it('names every missing detail at once', () => {
        expect(() => readCompany({})).toThrow(
            /COMPANY_NAME.*COMPANY_REGISTRATION.*COMPANY_TAX_ID.*COMPANY_ADDRESS.*CONTACT_EMAIL/,
        );
    });

    it('refuses a detail that spans lines', () => {
        const environment = companyEnvironment(dummyCompany);
        environment.COMPANY_ADDRESS = 'One line\nAnother line';

        expect(() => readCompany(environment)).toThrow(
            'COMPANY_ADDRESS must be on one line',
        );
    });

    it.each(['not an email', 'a@b', 'a@b.c?bcc=x@y.z', '<a@b.c>'])(
        'refuses %s as the contact address',
        (value) => {
            const environment = companyEnvironment(dummyCompany);
            environment.CONTACT_EMAIL = value;

            expect(() => readCompany(environment)).toThrow(
                'CONTACT_EMAIL is not an email address',
            );
        },
    );
});
