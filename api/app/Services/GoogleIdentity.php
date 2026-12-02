<?php

namespace App\Services;

use App\Exceptions\ApiException;
use App\Support\B64;
use App\Support\Email;
use App\Support\Origin;
use Illuminate\Http\Client\ConnectionException;
use Illuminate\Support\Facades\Http;
use RuntimeException;

/**
 * Redeems a Google authorization code for the identity it proves, and keeps nothing else Google gives.
 */
class GoogleIdentity
{
    public const GOOGLE_TOKEN_URL = 'https://oauth2.googleapis.com/token';

    private const ISSUERS = ['accounts.google.com', 'https://accounts.google.com'];

    /**
     * Refuses to run in production against a token endpoint that is not Google's, which only tests may stand in for.
     *
     * @param  bool  $production  Whether the environment is production
     * @param  string  $tokenUrl  The configured token endpoint
     */
    public static function guardTokenUrl(bool $production, string $tokenUrl): void
    {
        if ($production && $tokenUrl !== self::GOOGLE_TOKEN_URL) {
            throw new RuntimeException('GOOGLE_TOKEN_URL must be Google\'s own in production.');
        }
    }

    /**
     * Tells whether the service has a Google client, and an address of its own that a sign-in can be made for.
     *
     * @return bool True when a client id is configured
     */
    public function configured(): bool
    {
        return filled(config('services.google.client_id')) && filled(config('services.google.client_secret')) && Origin::current() !== null;
    }

    /**
     * Computes the nonce the Mac asked Google with when it signed in to this server, so a code another server was given is refused here.
     *
     * @param  string  $origin  This server's origin
     * @param  string  $seed  The random value the Mac made the nonce from
     * @return string The nonce as it is in the ID token
     */
    public static function nonce(string $origin, string $seed): string
    {
        // Each field behind its length, as the app writes them.
        $fields = array_map(fn (string $field): string => pack('N', strlen($field)).$field, ['ck1/google', $origin, $seed]);

        return B64::encode(hash('sha256', implode('', $fields), true));
    }

    /**
     * Redeems the code with the client secret and checks what Google returns.
     *
     * @param  string  $code  The authorization code from the browser
     * @param  string  $verifier  The PKCE verifier
     * @param  string  $redirect  The loopback redirect the browser used
     * @param  string  $nonce  What the Mac made the nonce of the authorization request from
     * @return array{sub: string, email: string, authoritative: bool} The identity Google vouches for
     */
    public function redeem(string $code, string $verifier, string $redirect, string $nonce): array
    {
        if (! $this->configured()) {
            throw new ApiException(404, 'google_not_configured');
        }

        if (! $this->isLoopback($redirect)) {
            throw new ApiException(422, 'invalid_redirect');
        }

        try {
            $response = Http::asForm()->timeout(10)->post((string) config('services.google.token_url'), [
                'grant_type' => 'authorization_code',
                'code' => $code,
                'code_verifier' => $verifier,
                'redirect_uri' => $redirect,
                'client_id' => config('services.google.client_id'),
                'client_secret' => config('services.google.client_secret'),
            ]);
        } catch (ConnectionException) {
            throw new ApiException(503, 'google_unreachable');
        }

        if ($response->failed()) {
            throw new ApiException(403, 'google_refused');
        }

        return $this->claims((string) $response->json('id_token'), self::nonce((string) Origin::current(), $nonce));
    }

    /**
     * Reads the ID token's claims. Its signature is not checked: it came straight from Google's token endpoint over TLS,
     * which OpenID Connect accepts in place of one.
     *
     * @param  string  $idToken  The JWT Google returned
     * @param  string  $nonce  The nonce that must be in it
     * @return array{sub: string, email: string, authoritative: bool} The identity
     */
    private function claims(string $idToken, string $nonce): array
    {
        $parts = explode('.', $idToken);
        $claims = count($parts) === 3 ? json_decode((string) B64::decode($parts[1]), true) : null;

        $valid = is_array($claims)
            && in_array($claims['iss'] ?? null, self::ISSUERS, true)
            && ($claims['aud'] ?? null) === config('services.google.client_id')
            && is_int($claims['exp'] ?? null) && $claims['exp'] > now()->timestamp
            && is_string($claims['nonce'] ?? null) && hash_equals($claims['nonce'], $nonce)
            && is_string($claims['sub'] ?? null) && $claims['sub'] !== '' && strlen($claims['sub']) <= 255
            && is_string($claims['email'] ?? null) && Email::normalize($claims['email']) !== null;

        if (! $valid) {
            throw new ApiException(403, 'google_token_invalid');
        }

        $email = (string) Email::normalize($claims['email']);
        $verified = in_array($claims['email_verified'] ?? false, [true, 'true'], true);
        // Google decides an address only for Gmail and for a Workspace domain (`hd`); any other address is just a claim.
        $authoritative = $verified && (str_ends_with($email, '@gmail.com') || filled($claims['hd'] ?? null));

        return ['sub' => $claims['sub'], 'email' => $email, 'authoritative' => $authoritative];
    }

    /**
     * Tells whether a redirect is the loopback address on a random port the app listens on.
     *
     * @param  string  $redirect  The redirect the Mac sent
     * @return bool True for `http://127.0.0.1:<port>/...` and nothing else
     */
    private function isLoopback(string $redirect): bool
    {
        $url = parse_url($redirect);

        return is_array($url)
            && ($url['scheme'] ?? null) === 'http'
            && ($url['host'] ?? null) === '127.0.0.1'
            && isset($url['port']) && $url['port'] >= 1024
            && ! isset($url['user']) && ! isset($url['pass']) && ! isset($url['fragment']);
    }
}
