<?php

namespace App\Http\Requests;

use App\Rules\Base64Url;
use App\Rules\CleanText;

/**
 * A challenge with the code mailed for it, and the Mac's name for the session it may open.
 */
class ChallengeCodeRequest extends ApiRequest
{
    /**
     * Describes the body.
     *
     * @return array<string, mixed>
     */
    public function rules(): array
    {
        return [
            'challenge' => ['required', 'string', new Base64Url(32)],
            'code' => ['required', 'string', 'regex:/^\d{8}$/D'],
            'name' => ['nullable', 'string', 'max:100', new CleanText],
        ];
    }
}
