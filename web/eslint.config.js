import js from '@eslint/js';
import astro from 'eslint-plugin-astro';
import jsxA11y from 'eslint-plugin-jsx-a11y';
import tseslint from 'typescript-eslint';

export default tseslint.config(
    { ignores: ['dist/', '.astro/', 'node_modules/'] },
    js.configs.recommended,
    ...tseslint.configs.recommended,
    ...astro.configs.recommended,
    {
        files: ['**/*.{ts,tsx,astro}'],
        plugins: { 'jsx-a11y': jsxA11y },
        rules: {
            ...jsxA11y.configs.recommended.rules,
            // Safari drops a list's role when its markers are hidden, so those lists name it.
            'jsx-a11y/no-redundant-roles': [
                'error',
                { ol: ['list'], ul: ['list'] },
            ],
        },
    },
);
