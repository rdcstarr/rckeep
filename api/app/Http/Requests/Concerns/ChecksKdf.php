<?php

namespace App\Http\Requests\Concerns;

use Illuminate\Validation\Rule;

/**
 * The key-derivation parameters a request may carry: the one set the server accepts.
 */
trait ChecksKdf
{
    /**
     * Describes the `kdf` member.
     *
     * @param  bool  $required  Whether the member must be there; otherwise it must come with `auth_key`
     * @return array<string, mixed>
     */
    protected function kdfRules(bool $required): array
    {
        return [
            'kdf' => [$required ? 'required' : 'required_with:auth_key', 'array:m,t,p'],
            'kdf.m' => ['required_with:kdf', 'integer', Rule::in([config('rckeep.kdf.m')])],
            'kdf.t' => ['required_with:kdf', 'integer', Rule::in([config('rckeep.kdf.t')])],
            'kdf.p' => ['required_with:kdf', 'integer', Rule::in([config('rckeep.kdf.p')])],
        ];
    }
}
