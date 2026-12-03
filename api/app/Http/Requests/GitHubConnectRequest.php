<?php

namespace App\Http\Requests;

use App\Rules\Base64Url;

/**
 * Connecting GitHub in Settings: the browser part's result with the current password's key.
 */
class GitHubConnectRequest extends GitHubCodeRequest
{
    /**
     * Describes the body.
     *
     * @return array<string, mixed>
     */
    public function rules(): array
    {
        return parent::rules() + ['current_auth_key' => ['required', new Base64Url(32)]];
    }
}
