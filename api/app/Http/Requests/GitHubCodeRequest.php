<?php

namespace App\Http\Requests;

use App\Rules\CleanText;

/**
 * What the Mac's browser part produced for GitHub: the code to redeem with the seed its verifier was made from, and the redirect.
 */
class GitHubCodeRequest extends ApiRequest
{
    /**
     * Describes the body.
     *
     * @return array<string, mixed>
     */
    public function rules(): array
    {
        return [
            'code' => ['required', 'string', 'max:2048', new CleanText],
            'seed' => ['required', 'string', 'min:43', 'max:128', 'regex:/\A[A-Za-z0-9_-]+\z/'],
            'redirect' => ['required', 'string', 'max:255', new CleanText],
            'name' => ['nullable', 'string', 'max:100', new CleanText],
        ];
    }
}
