<?php

namespace App\Http\Requests;

use App\Support\Email;
use Illuminate\Foundation\Http\FormRequest;
use Illuminate\Support\Arr;

/**
 * The base of every request: open to anybody, read from its JSON body only, whose rules say what a body must be.
 */
abstract class ApiRequest extends FormRequest
{
    /**
     * Names the members of the body that hold a UUID, so each is lower-cased before it is checked, kept or put into
     * anything that is hashed or authenticated with it.
     *
     * @return list<string> The members, in dot notation
     */
    protected function uuidFields(): array
    {
        return [];
    }

    /**
     * Lets the request through; who may ask is decided by the route's middleware and the controller.
     *
     * @return bool Always true
     */
    public function authorize(): bool
    {
        return true;
    }

    /**
     * Gives the data to validate: the JSON body and nothing from the query string.
     *
     * @return array<string, mixed> The members of the body
     */
    public function validationData(): array
    {
        return $this->json()->all();
    }

    /**
     * Reads one member of what was validated and nothing else, so a field that is not in the rules, or came in the query string, never
     * reaches the application; `all()` and the typed readers go through here.
     *
     * @param  string|null  $key  The member, in dot notation; all of them when null
     * @param  mixed  $default  What to give when the member is not there
     * @return mixed The value
     */
    public function input($key = null, $default = null): mixed
    {
        return data_get($this->validated(), $key, $default);
    }

    /**
     * Lower-cases every UUID of the body before anything reads it.
     */
    protected function prepareForValidation(): void
    {
        $body = $this->json()->all();

        foreach ($this->uuidFields() as $field) {
            if (is_string(Arr::get($body, $field))) {
                Arr::set($body, $field, strtolower(Arr::get($body, $field)));
            }
        }

        $this->json()->replace($body);
    }

    /**
     * Reads the email in its one spelling.
     *
     * @return string The normalised email, or an empty string when the request sent none that is valid
     */
    public function email(): string
    {
        return Email::normalize((string) $this->json('email')) ?? '';
    }
}
