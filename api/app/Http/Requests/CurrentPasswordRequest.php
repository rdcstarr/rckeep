<?php

namespace App\Http\Requests;

use App\Rules\Base64Url;

/**
 * The key of the current password, which Google settings ask for each time.
 */
class CurrentPasswordRequest extends ApiRequest
{
    /**
     * Describes the body.
     *
     * @return array<string, mixed>
     */
    public function rules(): array
    {
        return ['current_auth_key' => ['required', new Base64Url(32)]];
    }
}
