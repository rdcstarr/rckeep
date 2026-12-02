<?php

namespace App\Support;

/**
 * What a request's body may weigh and hold, told from its bytes before anything parses it.
 */
final class BodyLimit
{
    // The largest legitimate body is an item of 64 KiB of ciphertext, sent as base64url inside JSON.
    public const BYTES = 98304;

    // Names chosen to collide cost the parser the square of their number, and every member has a colon.
    private const COLONS = 1000;

    /**
     * Tells whether a body is larger than any legitimate one, or may hold more members.
     *
     * @param  string  $body  The body, or its first `BYTES + 1` bytes
     * @return bool True when it has to be refused unparsed
     */
    public static function exceeded(string $body): bool
    {
        return strlen($body) > self::BYTES || substr_count($body, ':') > self::COLONS;
    }
}
