<?php

namespace App\Exceptions;

use RuntimeException;

/**
 * A refusal the client is meant to read: a status and a stable code, nothing else about why.
 */
final class ApiException extends RuntimeException
{
    /**
     * Builds the refusal.
     *
     * @param  int  $status  The HTTP status
     * @param  string  $error  The stable code the client matches on
     * @param  array<string, mixed>  $extra  Further members of the body, where the contract has them
     * @param  array<string, string>  $headers  Headers to send, such as Retry-After
     */
    public function __construct(
        public readonly int $status,
        public readonly string $error,
        public readonly array $extra = [],
        public readonly array $headers = [],
    ) {
        parent::__construct($error);
    }
}
