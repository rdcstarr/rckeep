<?php

namespace App\Support;

/**
 * The address clients reach this server at, spelled as the app spells it, which is what their proofs are made for.
 */
final class Origin
{
    private const HTTPS = '~^https://((?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)*[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)(?::([0-9]{1,5}))?/?$~Di';

    /**
     * Reads the server's own origin from its configuration.
     *
     * @return string|null `https://host[:port]`, or null when the configured address is not an https origin
     */
    public static function current(): ?string
    {
        return self::of((string) config('app.url'));
    }

    /**
     * Spells an address as an origin: lower case, without its default port and without a path.
     *
     * @param  string  $url  The address as the operator wrote it
     * @return string|null `https://host[:port]`, or null when the address is anything else
     */
    public static function of(string $url): ?string
    {
        if (preg_match(self::HTTPS, $url, $parts) !== 1) {
            return null;
        }

        $port = (int) ($parts[2] ?? 443);

        return 'https://'.strtolower($parts[1]).($port === 443 ? '' : ":$port");
    }

    /**
     * Names the server to a person: its host, and its port when it is not the usual one.
     *
     * @return string What the app shows as the server too
     */
    public static function name(): string
    {
        return (string) preg_replace('~^https://~', '', self::current() ?? (string) config('app.url'));
    }
}
