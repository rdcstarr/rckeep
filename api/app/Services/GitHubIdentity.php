<?php

namespace App\Services;

use App\Exceptions\ApiException;
use App\Support\B64;
use App\Support\Email;
use App\Support\Loopback;
use App\Support\Origin;
use Illuminate\Http\Client\ConnectionException;
use Illuminate\Http\Client\PendingRequest;
use Illuminate\Support\Facades\Http;
use Illuminate\Support\Facades\Log;
use RuntimeException;

/**
 * Redeems a GitHub authorization code for the identity it proves, and keeps nothing else GitHub gives, the access token included.
 */
class GitHubIdentity
{
    public const GITHUB_TOKEN_URL = 'https://github.com/login/oauth/access_token';

    public const GITHUB_API_URL = 'https://api.github.com';

    /**
     * Refuses to run in production against endpoints that are not GitHub's, which only tests may stand in for.
     *
     * @param  bool  $production  Whether the environment is production
     * @param  string  $tokenUrl  The configured token endpoint
     * @param  string  $apiUrl  The configured API address
     */
    public static function guardUrls(bool $production, string $tokenUrl, string $apiUrl): void
    {
        if ($production && $tokenUrl !== self::GITHUB_TOKEN_URL) {
            throw new RuntimeException('GITHUB_TOKEN_URL must be GitHub\'s own in production.');
        }

        if ($production && $apiUrl !== self::GITHUB_API_URL) {
            throw new RuntimeException('GITHUB_API_URL must be GitHub\'s own in production.');
        }
    }

    /**
     * Tells whether the service has a GitHub client, and an address of its own that a sign-in can be made for.
     *
     * @return bool True when a client id and its secret are configured
     */
    public function configured(): bool
    {
        return filled(config('services.github.client_id')) && filled(config('services.github.client_secret')) && Origin::current() !== null;
    }

    /**
     * Gives the client id the app builds its authorization request with.
     *
     * @return string|null The client id, or null when GitHub is not set up
     */
    public function clientId(): ?string
    {
        return $this->configured() ? (string) config('services.github.client_id') : null;
    }

    /**
     * Computes the PKCE verifier the Mac asked GitHub with when it signed in to this server, so a code another server was given is refused by GitHub.
     *
     * @param  string  $origin  This server's origin
     * @param  string  $seed  The random value the Mac made the verifier from
     * @return string The verifier, 43 characters
     */
    public static function verifier(string $origin, string $seed): string
    {
        // Each field behind its length, as the app writes them.
        $fields = array_map(fn (string $field): string => pack('N', strlen($field)).$field, ['ck1/github', $origin, $seed]);

        return B64::encode(hash('sha256', implode('', $fields), true));
    }

    /**
     * Redeems the code with the client secret, reads who the token belongs to and has the token revoked once the response is sent.
     *
     * @param  string  $code  The authorization code from the browser
     * @param  string  $seed  What the Mac made the PKCE verifier of the authorization request from
     * @param  string  $redirect  The loopback redirect the browser used
     * @return array{sub: string, email: string, authoritative: bool} The identity GitHub shows, never an authoritative one
     */
    public function redeem(string $code, string $seed, string $redirect): array
    {
        if (! $this->configured()) {
            throw new ApiException(404, 'github_not_configured');
        }

        if (! Loopback::accepts($redirect)) {
            throw new ApiException(422, 'invalid_redirect');
        }

        try {
            $response = Http::asForm()->acceptJson()->timeout(10)->post((string) config('services.github.token_url'), [
                'client_id' => config('services.github.client_id'),
                'client_secret' => config('services.github.client_secret'),
                'code' => $code,
                'redirect_uri' => $redirect,
                'code_verifier' => self::verifier((string) Origin::current(), $seed),
            ]);
        } catch (ConnectionException) {
            throw new ApiException(503, 'github_unreachable');
        }

        // A bad code or verifier is answered with HTTP 200 and an `error` member, so the token is what says it worked.
        $token = $response->json('access_token');

        if (! is_string($token) || $token === '') {
            throw new ApiException(403, 'github_refused');
        }

        // Whatever happens next, even a refusal, the token must not outlive the request.
        defer(fn () => $this->revoke($token))->always();

        $id = $this->read($token, '/user')['id'] ?? null;

        if (! is_int($id)) {
            throw new ApiException(403, 'github_refused');
        }

        return ['sub' => (string) $id, 'email' => $this->primaryVerified($this->read($token, '/user/emails')), 'authoritative' => false];
    }

    /**
     * Picks the address GitHub calls primary and has verified.
     *
     * @param  array<array-key, mixed>  $emails  The list `/user/emails` answered with
     * @return string The address, in its one spelling
     */
    private function primaryVerified(array $emails): string
    {
        foreach ($emails as $entry) {
            if (is_array($entry) && ($entry['primary'] ?? false) === true && ($entry['verified'] ?? false) === true && is_string($entry['email'] ?? null)) {
                return Email::normalize($entry['email']) ?? throw new ApiException(403, 'github_no_email');
            }
        }

        throw new ApiException(403, 'github_no_email');
    }

    /**
     * Revokes the access token at GitHub. A failure changes nothing, and is logged without the token.
     *
     * @param  string  $token  The access token
     */
    private function revoke(string $token): void
    {
        $clientId = (string) config('services.github.client_id');

        try {
            $response = $this->client()->withBasicAuth($clientId, (string) config('services.github.client_secret'))
                ->delete($this->url("/applications/$clientId/token"), ['access_token' => $token]);
        } catch (ConnectionException) {
            // Neither the exception nor its trace is logged: a trace may print the first characters of the token.
            Log::warning('GitHub did not answer the revocation of an access token.');

            return;
        }

        if ($response->status() !== 204) {
            Log::warning('GitHub did not revoke an access token.', ['status' => $response->status()]);
        }
    }

    /**
     * Reads one path of the API as the owner of a token.
     *
     * @param  string  $token  The access token
     * @param  string  $path  The path, starting with a slash
     * @return array<array-key, mixed> The answer's JSON
     */
    private function read(string $token, string $path): array
    {
        try {
            $response = $this->client()->withToken($token)->get($this->url($path));
        } catch (ConnectionException) {
            throw new ApiException(503, 'github_unreachable');
        }

        $json = $response->json();

        if ($response->failed() || ! is_array($json)) {
            throw new ApiException(403, 'github_refused');
        }

        return $json;
    }

    /**
     * Starts a call to the API with what GitHub requires of every one.
     *
     * @return PendingRequest The request
     */
    private function client(): PendingRequest
    {
        return Http::withUserAgent('Rckeep')->accept('application/vnd.github+json')->timeout(10);
    }

    /**
     * Spells the address of an API path.
     *
     * @param  string  $path  The path, starting with a slash
     * @return string The full address
     */
    private function url(string $path): string
    {
        return rtrim((string) config('services.github.api_url'), '/').$path;
    }
}
