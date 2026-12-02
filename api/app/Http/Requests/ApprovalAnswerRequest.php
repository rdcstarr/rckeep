<?php

namespace App\Http\Requests;

use App\Rules\Base64Url;

/**
 * A signed-in Mac's answer to a new Mac: the account key wrapped under the six words, and the hash of their proof.
 */
class ApprovalAnswerRequest extends ApiRequest
{
    /**
     * Describes the body.
     *
     * @return array<string, mixed>
     */
    public function rules(): array
    {
        return [
            'ciphertext' => ['required', new Base64Url(40, 512)],
            'proof_hash' => ['required', new Base64Url(32)],
        ];
    }
}
