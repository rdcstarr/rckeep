<?php

namespace App\Support;

/**
 * The address a Mac's browser part listens on while a provider sends the owner back.
 */
final class Loopback
{
    /**
     * Tells whether a redirect is the loopback address on a random port the app listens on.
     *
     * @param  string  $redirect  The redirect the Mac sent
     * @return bool True for `http://127.0.0.1:<port>/...` and nothing else
     */
    public static function accepts(string $redirect): bool
    {
        $url = parse_url($redirect);

        return is_array($url)
            && ($url['scheme'] ?? null) === 'http'
            && ($url['host'] ?? null) === '127.0.0.1'
            && isset($url['port']) && $url['port'] >= 1024
            && ! isset($url['user']) && ! isset($url['pass']) && ! isset($url['fragment']);
    }
}
