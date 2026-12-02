<?php

namespace App\Rules;

use App\Support\Email;
use Closure;
use Illuminate\Contracts\Validation\ValidationRule;

/**
 * An address in a form the mailer accepts.
 */
final class ValidEmail implements ValidationRule
{
    /**
     * Checks the value.
     *
     * @param  string  $attribute  The field
     * @param  mixed  $value  What the client sent
     * @param  Closure  $fail  Called when the value is not acceptable
     */
    public function validate(string $attribute, mixed $value, Closure $fail): void
    {
        if (! is_string($value) || Email::normalize($value) === null) {
            $fail('The :attribute is not valid.');
        }
    }
}
