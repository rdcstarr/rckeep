<?php

namespace App\Rules;

use Closure;
use Illuminate\Contracts\Validation\ValidationRule;

/**
 * Text that is valid UTF-8 and holds no control, formatting or unassigned character, so it is safe in a log and on a screen.
 */
final class CleanText implements ValidationRule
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
        if (! is_string($value) || ! mb_check_encoding($value, 'UTF-8') || preg_match('/^\P{C}*$/u', $value) !== 1) {
            $fail('The :attribute is not valid.');
        }
    }
}
