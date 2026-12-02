<?php

namespace App\Support;

/**
 * Base64url without padding: how every binary value crosses the wire.
 */
final class B64
{
    /**
     * Writes bytes as base64url text.
     *
     * @param  string  $raw  The bytes to write
     * @return string The unpadded base64url text
     */
    public static function encode(string $raw): string
    {
        return rtrim(strtr(base64_encode($raw), '+/', '-_'), '=');
    }

    /**
     * Reads base64url text back into bytes, refusing anything but the one canonical spelling.
     *
     * @param  string  $text  The text a client sent
     * @return string|null The bytes, or null when the text is not canonical base64url
     */
    public static function decode(string $text): ?string
    {
        // Only the canonical spelling encodes back to itself, so padding, whitespace and the standard alphabet come out as null here.
        $raw = base64_decode(strtr($text, '-_', '+/'), true);

        return $raw !== false && self::encode($raw) === $text ? $raw : null;
    }
}
