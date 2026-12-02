<?php

namespace App\Http\Requests;

use App\Http\Requests\Concerns\ChecksKdf;
use App\Rules\Base64Url;
use App\Rules\CleanText;

/**
 * A new password: with a recovery grant, or with a session and the current password's key.
 */
class PasswordRequest extends ApiRequest
{
    use ChecksKdf;

    /**
     * Describes the body.
     *
     * @return array<string, mixed>
     */
    public function rules(): array
    {
        return [
            'grant' => ['nullable', 'string', new Base64Url(32)],
            'current_auth_key' => ['required_without:grant', 'prohibits:grant', new Base64Url(32)],
            'name' => ['nullable', 'string', 'max:100', new CleanText],
            'auth_key' => ['required', new Base64Url(32)],
            'password_slot' => ['required', new Base64Url(40, 512)],
        ] + $this->kdfRules(true);
    }
}
