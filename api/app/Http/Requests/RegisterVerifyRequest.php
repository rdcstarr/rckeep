<?php

namespace App\Http\Requests;

use App\Rules\Base64Url;

/**
 * The handle a registration code was asked for under, with the code mailed to the address.
 */
class RegisterVerifyRequest extends ApiRequest
{
    /**
     * Describes the body.
     *
     * @return array<string, mixed>
     */
    public function rules(): array
    {
        return [
            'handle' => ['required', 'string', new Base64Url(32)],
            'code' => ['required', 'string', 'regex:/^\d{8}$/D'],
        ];
    }
}
