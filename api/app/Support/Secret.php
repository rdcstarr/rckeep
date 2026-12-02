<?php

namespace App\Support;

/**
 * A random handle given to a client, of which the service keeps only a keyed hash.
 */
final class Secret
{
    /**
     * Makes a new random handle.
     *
     * @return string 32 random bytes as base64url
     */
    public static function make(): string
    {
        return B64::encode(random_bytes(32));
    }

    /**
     * Hashes a handle for storage and lookup under the server key, separately for each kind, so a database that is only read
     * gives nothing to look rows up with and a hash made for one use is no hash for another.
     *
     * @param  string  $kind  What the handle is: `handle`, `grant` or `challenge`
     * @param  string  $secret  The handle a client holds
     * @return string The hash the service stores
     */
    public static function hash(string $kind, string $secret): string
    {
        return app(ServerKey::class)->mac("secret:$kind", $secret);
    }
}
