<?php

namespace App\Http\Requests;

use App\Rules\Base64Url;
use App\Rules\ValidEmail;

/**
 * Signing in: the address and the key derived from the password.
 */
class LoginRequest extends ApiRequest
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
            'auth_key' => ['required', new Base64Url(32)],
        ];
    }
}
