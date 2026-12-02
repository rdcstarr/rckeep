<?php

namespace App\Http\Requests;

use App\Rules\Base64Url;
use Illuminate\Validation\Rule;

/**
 * One item as a Mac writes it: its kind, the revision the Mac names, whether it is a tombstone and the ciphertext.
 */
class VaultItemRequest extends ApiRequest
{
    /**
     * Describes the body.
     *
     * @return array<string, mixed>
     */
    public function rules(): array
    {
        return [
            'kind' => ['required', Rule::in(['storage', 'phrase'])],
            'revision' => ['required', 'integer', 'min:1', 'max:9007199254740991'],
            'deleted' => ['required', 'boolean'],
            'ciphertext' => ['required', new Base64Url(41, 65536)],
        ];
    }
}
