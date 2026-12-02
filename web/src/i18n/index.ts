import en from './en.json';

/** One piece of a policy section, drawn as the element its type names. */
export type PolicyBlock =
    | { type: 'paragraph'; text: string }
    | { type: 'heading'; text: string }
    | { type: 'list'; items: string[] }
    | { type: 'address'; lines: string[] }
    | { type: 'table'; head: string[]; rows: string[][] };

/** One titled band of a policy page. */
export interface PolicySection {
    title: string;
    blocks: PolicyBlock[];
}

/** Walks a dotted key through the English strings. */
function read(key: string): unknown {
    return key
        .split('.')
        .reduce<unknown>(
            (node, part) =>
                typeof node === 'object' && node !== null
                    ? (node as Record<string, unknown>)[part]
                    : undefined,
            en,
        );
}

/** Returns one English interface string and fails the build for a missing key. */
export function t(key: string): string {
    const value = read(key);

    if (typeof value !== 'string') {
        throw new Error(`Missing translation: en.${key}`);
    }

    return value;
}

/** Returns a list of English interface strings and fails the build for a missing key. */
export function tList(key: string): string[] {
    const value = read(key);

    if (
        !Array.isArray(value) ||
        value.some((item) => typeof item !== 'string')
    ) {
        throw new Error(`Missing translation: en.${key}`);
    }

    return value as string[];
}

/** Returns the sections of a policy page and fails the build for a missing key. */
export function tSections(key: string): PolicySection[] {
    const value = read(key);

    if (!Array.isArray(value)) {
        throw new Error(`Missing translation: en.${key}`);
    }

    return value as PolicySection[];
}
