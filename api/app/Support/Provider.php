<?php

namespace App\Support;

/**
 * An outside service that proves who somebody is, and the column that holds the identity it proves.
 */
enum Provider: string
{
    case Google = 'google';
    case GitHub = 'github';

    /**
     * Names the column of accounts, codes, grants and challenges that holds this provider's identity.
     *
     * @return string The column
     */
    public function column(): string
    {
        return match ($this) {
            self::Google => 'google_sub',
            self::GitHub => 'github_id',
        };
    }

    /**
     * Names the error a request for this provider gives, such as `github_in_use`.
     *
     * @param  string  $reason  What went wrong
     * @return string The error code
     */
    public function error(string $reason): string
    {
        return "{$this->value}_$reason";
    }
}
