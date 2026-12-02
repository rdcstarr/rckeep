<?php

namespace Tests\Concerns;

use App\Mail\CodeMail;
use App\Services\GoogleIdentity;
use App\Services\Grants;
use App\Support\B64;
use App\Support\Email;
use App\Support\ServerKey;
use Illuminate\Http\Client\Factory as HttpFactory;
use Illuminate\Http\JsonResponse;
use Illuminate\Support\Facades\Http;
use Illuminate\Support\Facades\Mail;
use Illuminate\Support\Str;
use Illuminate\Testing\TestResponse;
use Laravel\Sanctum\PersonalAccessToken;
use Tests\Support\CountingServerKey;

/**
 * What a Mac does, in tests: calls with the client's User-Agent and the secrets a client would hold.
 */
trait TalksToTheApi
{
    protected string $clientVersion = '0.3.0';

    /**
     * @var list<string> Every long string that crossed the wire in this test, in either direction.
     */
    protected array $exchanged = [];

    /**
     * @var list<string> The bodies of every refusal and failure this test provoked.
     */
    protected array $failures = [];

    /**
     * Calls an endpoint under /v1 as a current client.
     *
     * @param  string  $method  The HTTP method
     * @param  string  $uri  The path after /v1
     * @param  array<string, mixed>  $body  The JSON body
     * @param  string|null  $token  The session token to send
     * @param  array<string, string>  $headers  Further headers
     * @return TestResponse<JsonResponse> The response
     */
    protected function api(string $method, string $uri, array $body = [], ?string $token = null, array $headers = []): TestResponse
    {
        // A guard keeps the user of the previous request in a test, where in production every request is its own process.
        $this->app['auth']->forgetGuards();

        $headers += ['User-Agent' => 'Rckeep/'.$this->clientVersion, 'Accept' => 'application/json'];

        if ($token !== null) {
            $headers['Authorization'] = "Bearer $token";
        }

        $response = $this->json($method, '/v1/'.$uri, $body, $headers);

        $this->lastCall = ['headers' => $headers, 'body' => $body, 'response' => $response];

        $this->remember($body);
        $this->remember($token ?? '');
        $this->remember((array) $response->json());

        if ($response->getStatusCode() >= 400) {
            $this->failures[] = (string) $response->getContent();
        }

        return $response;
    }

    /**
     * Notes every long string of a body, other than an id or an address, as something a log must never hold.
     *
     * @param  array<mixed>|string  $value  A request or response body, or one string
     */
    private function remember(array|string $value): void
    {
        $value = (array) $value;
        array_walk_recursive($value, function (mixed $leaf): void {
            if (is_string($leaf) && strlen($leaf) >= 20 && ! Str::isUuid($leaf) && ! str_contains($leaf, '@')) {
                $this->exchanged[] = $leaf;
            }
        });
    }

    /**
     * Makes random bytes as base64url, as a client's derived keys and ciphertexts look to the server.
     *
     * @param  int  $bytes  How many bytes
     * @return string The base64url text
     */
    protected function bytes(int $bytes = 32): string
    {
        return B64::encode(random_bytes($bytes));
    }

    /**
     * Reads the last code mailed to an address.
     *
     * @param  string  $email  The address
     * @return string The eight digits
     */
    protected function codeFor(string $email): string
    {
        $mail = Mail::sent(CodeMail::class, fn (CodeMail $m) => $m->hasTo(Email::normalize($email) ?? $email))->last();

        return $mail->code;
    }

    /**
     * Builds what a Mac would hold for a new account.
     *
     * @param  string  $email  The account's address
     * @return array<string, mixed> The secrets, none yet registered
     */
    protected function secrets(string $email): array
    {
        return [
            'email' => $email,
            'account_id' => (string) Str::uuid(),
            'kdf' => ['m' => 262144, 't' => 3, 'p' => 4],
            'auth_key' => $this->bytes(),
            'password_slot' => $this->bytes(73),
            'rec_auth' => $this->bytes(),
            'recovery_slot' => $this->bytes(73),
            'phrase_item' => ['id' => (string) Str::uuid(), 'revision' => 1, 'ciphertext' => $this->bytes(553)],
        ];
    }

    /**
     * Gets a registration grant for an address the way a Mac does: ask for a code, then give it.
     *
     * @param  string  $email  The address
     * @return string The grant
     */
    protected function grantFor(string $email): string
    {
        $handle = $this->startRegistration($email);

        return $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $this->codeFor($email)])->assertOk()->json('grant');
    }

    /**
     * Asks for a registration code the way a Mac does and keeps the handle the answer gives.
     *
     * @param  string  $email  The address
     * @return string The handle the code is scoped to
     */
    protected function startRegistration(string $email): string
    {
        return $this->api('POST', 'auth/register/start', ['email' => $email])->assertOk()->json('handle');
    }

    /**
     * Writes the request that creates an account from its secrets and a grant.
     *
     * @param  array<string, mixed>  $secrets  What `secrets()` made
     * @param  string  $grant  The registration grant
     * @return array<string, mixed> The body of `POST auth/register`
     */
    protected function registrationBody(array $secrets, string $grant): array
    {
        return ['grant' => $grant, 'name' => 'First Mac'] + array_intersect_key($secrets, array_flip([
            'account_id', 'kdf', 'auth_key', 'password_slot', 'rec_auth', 'recovery_slot', 'phrase_item',
        ]));
    }

    /**
     * Creates an account with a password through the whole registration flow.
     *
     * @param  string  $email  The address
     * @return array<string, mixed> The secrets and the first session's `token`
     */
    protected function createAccount(string $email = 'owner@example.test'): array
    {
        $secrets = $this->secrets($email);
        $grant = $this->grantFor($email);
        $secrets['token'] = $this->api('POST', 'auth/register', $this->registrationBody($secrets, $grant))->assertCreated()->json('token');

        return $secrets;
    }

    /**
     * Signs in on a new Mac through the whole flow: the password's key, then the mailed code.
     *
     * @param  array<string, mixed>  $account  What `createAccount()` returned
     * @param  string  $name  The new Mac's name
     * @return string The new session's token
     */
    protected function signIn(array $account, string $name = 'Second Mac'): string
    {
        $challenge = $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->assertOk()->json('challenge');

        return $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $this->codeFor($account['email']), 'name' => $name])->assertOk()->json('token');
    }

    /**
     * Reads the name a session was started under, as the sessions list shows it.
     *
     * @param  string  $token  The session's token
     * @return string The Mac's name
     */
    protected function sessionName(string $token): string
    {
        return PersonalAccessToken::findToken($token)->name;
    }

    /**
     * Swaps in a server key that counts hashing work, and returns it.
     *
     * @return CountingServerKey The counting key now bound in the container
     */
    protected function countHashing(): CountingServerKey
    {
        $key = new CountingServerKey((string) config('rckeep.server_key'));
        $this->app->instance(ServerKey::class, $key);

        return $key;
    }

    /**
     * Makes an account that can only be opened with Google, as registering with Google does.
     *
     * @param  string  $email  The account's address
     * @param  string  $sub  The Google identifier connected to it
     * @return array<string, mixed> The secrets and the first session's `token`
     */
    protected function createGoogleAccount(string $email = 'owner@example.test', string $sub = 'google-sub-1'): array
    {
        $secrets = $this->secrets($email);
        $grant = app(Grants::class)->issue(Grants::REGISTER, ['email' => $email, 'google_sub' => $sub]);
        $body = $this->registrationBody($secrets, $grant);
        unset($body['kdf'], $body['auth_key'], $body['password_slot']);
        $secrets['token'] = $this->api('POST', 'auth/register', $body)->assertCreated()->json('token');

        return $secrets;
    }

    /**
     * Stands in for Google's token endpoint with an ID token in the documented shape.
     *
     * @param  array<string, mixed>  $claims  Claims that replace the valid defaults
     * @param  int  $status  The HTTP status the stand-in answers with
     */
    protected function standInGoogle(array $claims = [], int $status = 200): void
    {
        $this->standInTokenEndpoint(Http::response($status === 200
            ? ['id_token' => $this->idToken($claims), 'access_token' => 'google-access-token-secret']
            : ['error' => 'invalid_grant'], $status));
    }

    /**
     * Makes an ID token in the documented shape, unsigned as the stand-in's are.
     *
     * @param  array<string, mixed>  $claims  Claims that replace the valid defaults; a null removes the claim
     * @return string The three dot-separated parts
     */
    protected function idToken(array $claims = []): string
    {
        $claims += [
            'iss' => 'https://accounts.google.com',
            'aud' => config('services.google.client_id'),
            'exp' => now()->addHour()->timestamp,
            // What the Mac asked Google with, for this server.
            'nonce' => GoogleIdentity::nonce('https://rckeep.test', 'nonce-1'),
            'sub' => 'google-sub-1',
            'email' => 'owner@gmail.com',
            'email_verified' => true,
        ];
        $claims = array_filter($claims, fn ($value) => $value !== null);

        return B64::encode('{"alg":"RS256"}').'.'.B64::encode(json_encode($claims)).'.'.B64::encode('signature');
    }

    /**
     * Makes the token endpoint answer every request with the given answer and nothing else.
     *
     * @param  mixed  $answer  A response, or a callback that gets the request and the client's options and returns one
     */
    protected function standInTokenEndpoint(mixed $answer): void
    {
        // A fresh client, because the first stub that matches wins and an earlier stand-in would answer for this one.
        Http::swap(new HttpFactory);
        Http::preventStrayRequests();
        Http::fake([config('services.google.token_url') => $answer]);
    }

    /**
     * Writes what the browser part gives the Mac to send.
     *
     * @param  array<string, mixed>  $over  Members that replace the defaults
     * @return array<string, mixed> The body of `POST auth/google`
     */
    protected function googleBody(array $over = []): array
    {
        return $over + [
            'code' => 'authorization-code',
            'verifier' => str_repeat('v', 43),
            'redirect' => 'http://127.0.0.1:51234/callback',
            'nonce' => 'nonce-1',
            'name' => 'New Mac',
        ];
    }

    /**
     * Makes what the new Mac and a signed-in Mac derive from six words: the proof and its hash.
     *
     * @return array{appr_auth: string, proof_hash: string} The key the new Mac proves with and the hash the approver sends
     */
    protected function sixWords(): array
    {
        $apprAuth = random_bytes(32);

        return ['appr_auth' => B64::encode($apprAuth), 'proof_hash' => B64::encode(hash('sha256', $apprAuth, true))];
    }
}
