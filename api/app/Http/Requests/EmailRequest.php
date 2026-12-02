<?php

namespace App\Http\Requests;

use App\Rules\ValidEmail;

/**
 * A request that names an address: parameter lookup and the start of a registration.
 */
class EmailRequest extends ApiRequest
{
    /**
     * Describes the body.
     *
     * @return array<string, mixed>
     */
    public function rules(): array
    {
        return ['email' => ['required', 'string', 'max:254', new ValidEmail]];
    }
}
