<?php

namespace App\Rules;

use App\Support\B64;
use Closure;
use Illuminate\Contracts\Validation\ValidationRule;

/**
 * A canonical base64url string whose decoded length is within bounds.
 */
final class Base64Url implements ValidationRule
{
    /**
     * Sets the bounds.
     *
     * @param  int  $min  The fewest bytes it may decode to
     * @param  int|null  $max  The most bytes; null means exactly `$min`
     */
    public function __construct(private readonly int $min, private readonly ?int $max = null) {}

    /**
     * Checks the value.
     *
     * @param  string  $attribute  The field
     * @param  mixed  $value  What the client sent
     * @param  Closure  $fail  Called when the value is not acceptable
     */
    public function validate(string $attribute, mixed $value, Closure $fail): void
    {
        $raw = is_string($value) ? B64::decode($value) : null;
        $length = $raw === null ? -1 : strlen($raw);

        if ($length < $this->min || $length > ($this->max ?? $this->min)) {
            $fail('The :attribute is not valid.');
        }
    }
}
