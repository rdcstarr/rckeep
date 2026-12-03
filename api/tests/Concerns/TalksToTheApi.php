<?php

namespace Tests\Concerns;

use App\Mail\CodeMail;
use App\Services\GitHubIdentity;
use App\Services\GoogleIdentity;
use App\Services\Grants;
use App\Support\B64;
use App\Support\Email;
use App\Support\ServerKey;
use Illuminate\Http\Client\Factory as HttpFactory;
use Illuminate\Http\Client\Request as HttpRequest;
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
    /**
     * The access token GitHub's stand-in hands out, which no table, log or answer may ever hold.
     */
    protected const GITHUB_TOKEN = 'gho_standin_access_token_0123456789abcdef';

    protected string $clientVersion = '0.3.0';

    /**
     * @var list<int|float|null> The time each call to GitHub's stand-in was given, in the order they were made.
     */
    protected array $githubTimeouts = [];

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
     * Makes an account that can only be opened with GitHub, as registering with GitHub does.
     *
     * @param  string  $email  The account's address
     * @param  string  $id  The GitHub identifier connected to it
     * @return array<string, mixed> The secrets and the first session's `token`
     */
    protected function createGitHubAccount(string $email = 'owner@example.test', string $id = '583231'): array
    {
        $secrets = $this->secrets($email);
        $grant = app(Grants::class)->issue(Grants::REGISTER, ['email' => $email, 'github_id' => $id]);
        $body = $this->registrationBody($secrets, $grant);
        unset($body['kdf'], $body['auth_key'], $body['password_slot']);
        $secrets['token'] = $this->api('POST', 'auth/register', $body)->assertCreated()->json('token');

        return $secrets;
    }

    /**
     * Stands in for GitHub: the token endpoint, the two API reads and the revocation. As GitHub does, the token endpoint
     * enforces PKCE S256 against the challenge the Mac made for the origin it was signing in to, and answers a code it refuses
     * with HTTP 200 and an `error` member.
     *
     * @param  array<string, mixed>  $over  `id`, `emails` (GitHub's entries), `origin` and `seed` the Mac signed in with, `user` and `revoke` statuses, `token`, an answer that replaces the token endpoint's, and `stubs`, answers by address that take the place of any of the four
     */
    protected function standInGitHub(array $over = []): void
    {
        $over += [
            'id' => 583231,
            'emails' => [['email' => 'noreply@example.test', 'primary' => false, 'verified' => true], ['email' => 'Octocat@Example.test', 'primary' => true, 'verified' => true]],
            'origin' => 'https://rckeep.test',
            'seed' => $this->githubSeed(),
            'user' => 200,
            'revoke' => 204,
            'token' => null,
            'stubs' => [],
        ];
        $challenge = B64::encode(hash('sha256', GitHubIdentity::verifier($over['origin'], $over['seed']), true));
        $api = (string) config('services.github.api_url');
        $signedIn = fn (HttpRequest $request): bool => $request->hasHeader('User-Agent', 'Rckeep') && $request->hasHeader('Authorization', 'Bearer '.self::GITHUB_TOKEN);
        $read = fn (mixed $body, int $status = 200) => fn (HttpRequest $request) => $signedIn($request) ? Http::response($body, $status) : Http::response(['message' => 'Bad credentials'], 401);
        $basic = 'Basic '.base64_encode(config('services.github.client_id').':'.config('services.github.client_secret'));
        $this->githubTimeouts = [];
        // Notes the time each call was given, which only the client's options say.
        $timed = fn (mixed $answer) => function (HttpRequest $request, array $options) use ($answer) {
            $this->githubTimeouts[] = $options['timeout'] ?? null;

            return is_callable($answer) ? $answer($request) : $answer;
        };

        // A fresh client, because the first stub that matches wins and an earlier stand-in would answer for this one.
        Http::swap(new HttpFactory);
        Http::preventStrayRequests();
        Http::fake($over['stubs'] + [
            config('services.github.token_url') => $timed($over['token'] ?? fn (HttpRequest $request) => hash_equals($challenge, B64::encode(hash('sha256', (string) $request['code_verifier'], true)))
                ? Http::response(['access_token' => self::GITHUB_TOKEN, 'token_type' => 'bearer', 'scope' => 'user:email'])
                : Http::response(['error' => 'bad_verification_code', 'error_description' => 'The code passed is incorrect or expired.'])),
            "$api/user" => $timed($read(['id' => $over['id'], 'login' => 'octocat'], $over['user'])),
            "$api/user/emails" => $timed($read($over['emails'])),
            "$api/applications/".config('services.github.client_id').'/token' => $timed(fn (HttpRequest $request) => $request->hasHeader('Authorization', $basic) && $request['access_token'] === self::GITHUB_TOKEN
                ? Http::response('', $over['revoke'])
                : Http::response(['message' => 'Requires authentication'], 401)),
        ]);
    }

    /**
     * Makes the seed a Mac made its PKCE verifier from.
     *
     * @return string 43 URL-safe characters
     */
    protected function githubSeed(): string
    {
        return str_repeat('s', 43);
    }

    /**
     * Writes what the browser part gives the Mac to send to GitHub.
     *
     * @param  array<string, mixed>  $over  Members that replace the defaults
     * @return array<string, mixed> The body of `POST auth/github`
     */
    protected function githubBody(array $over = []): array
    {
        return $over + [
            'code' => 'authorization-code',
            'seed' => $this->githubSeed(),
            'redirect' => 'http://127.0.0.1:51234/callback',
            'name' => 'New Mac',
        ];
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
