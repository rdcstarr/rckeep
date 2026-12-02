<?php

namespace App\Http\Requests;

use App\Rules\Base64Url;
use App\Rules\ValidEmail;

/**
 * Starting a recovery: the address and the key derived from the 24 words.
 */
class RecoverRequest extends ApiRequest
{
    /**
     * Describes the body.
     *
     * @return array<string, mixed>
     */
    public function rules(): array
    {
        return [
            'email' => ['required', 'string', 'max:254', new ValidEmail],
            'rec_auth' => ['required', new Base64Url(32)],
        ];
    }
}
