<?php

namespace App\Http\Requests;

use App\Rules\CleanText;

/**
 * What the Mac's browser part produced: the code to redeem with its verifier, redirect and nonce.
 */
class GoogleCodeRequest extends ApiRequest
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
            'verifier' => ['required', 'string', 'min:43', 'max:128', new CleanText],
            'redirect' => ['required', 'string', 'max:255', new CleanText],
            'nonce' => ['required', 'string', 'max:255', new CleanText],
            'name' => ['nullable', 'string', 'max:100', new CleanText],
        ];
    }
}
