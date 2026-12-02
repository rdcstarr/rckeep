<?php

namespace App\Http\Requests;

use App\Http\Requests\Concerns\ChecksKdf;
use App\Rules\Base64Url;
use App\Rules\CleanText;

/**
 * The creation of an account: a grant, the slots, the verifiers and the `phrase` item. Nothing here names an email or a Google identity.
 */
class RegisterRequest extends ApiRequest
{
    use ChecksKdf;

    /**
     * Names the members that hold a UUID.
     *
     * @return list<string> The members
     */
    protected function uuidFields(): array
    {
        return ['account_id', 'phrase_item.id'];
    }

    /**
     * Describes the body.
     *
     * @return array<string, mixed>
     */
    public function rules(): array
    {
        return [
            'grant' => ['required', 'string', new Base64Url(32)],
            'account_id' => ['required', 'uuid'],
            'name' => ['nullable', 'string', 'max:100', new CleanText],
            'auth_key' => ['nullable', 'required_with:password_slot', new Base64Url(32)],
            'password_slot' => ['nullable', 'required_with:auth_key', new Base64Url(40, 512)],
            'rec_auth' => ['required', new Base64Url(32)],
            'recovery_slot' => ['required', new Base64Url(40, 512)],
            'phrase_item' => ['required', 'array:id,revision,ciphertext'],
            'phrase_item.id' => ['required', 'uuid'],
            'phrase_item.revision' => ['required', 'integer', 'min:1', 'max:9007199254740991'],
            'phrase_item.ciphertext' => ['required', new Base64Url(41, 65536)],
        ] + $this->kdfRules(false);
    }
}
