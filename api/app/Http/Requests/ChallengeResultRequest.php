<?php

namespace App\Http\Requests;

use App\Rules\Base64Url;

/**
 * The new Mac asking what became of its challenge, with the proof of the words it shows.
 */
class ChallengeResultRequest extends ApiRequest
{
    /**
     * Names the members that hold a UUID.
     *
     * @return list<string> The members
     */
    protected function uuidFields(): array
    {
        return ['challenge'];
    }

    /**
     * Describes the body.
     *
     * @return array<string, mixed>
     */
    public function rules(): array
    {
        return [
            'challenge' => ['required', 'uuid'],
            'secret' => ['required', new Base64Url(32)],
            'appr_auth' => ['required', new Base64Url(32)],
        ];
    }
}
