<?php

namespace App\Http\Requests;

use App\Rules\Base64Url;

/**
 * Opening a Google challenge with the account's 24 words instead of an approval.
 */
class GoogleRecoverRequest extends ApiRequest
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
            'rec_auth' => ['required', new Base64Url(32)],
        ];
    }
}
