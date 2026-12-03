<?php

namespace Tests\Feature;

use App\Models\Account;
use Illuminate\Http\Client\ConnectionException;
use Illuminate\Http\Client\Factory as HttpFactory;
use Illuminate\Support\Facades\Http;
use Illuminate\Support\Str;
use Tests\Concerns\TalksToTheApi;
use Tests\Support\Contract;
use Tests\TestCase;

/**
 * Drives every endpoint into every answer it gives and compares what it says with the example files the client is tested against.
 * Run with `RECORD_CONTRACT=1` to write them again after an intended change to the contract.
 */
class ContractExamplesTest extends TestCase
{
    use TalksToTheApi;

    private Contract $contract;

    /**
     * Notes the last call as an example of an endpoint's answer.
     *
     * @param  string  $endpoint  The method and path template
     * @param  string  $name  What the example shows
     */
    private function example(string $endpoint, string $name): void
    {
        $call = $this->lastCall;
        $headers = array_intersect_key($call['headers'], array_flip(['User-Agent', 'Authorization', 'If-Match', 'If-None-Match']));
        $response = $call['response'];
        $retry = $response->headers->has('Retry-After') ? ['Retry-After' => '<int>'] : [];

        $this->contract->record($endpoint, $name, $headers, $call['body'], $response->getStatusCode(), $retry, $response->json());
    }

    /**
     * Builds a request that sets a new password.
     *
     * @param  array<string, mixed>  $account  What `createAccount()` returned
     * @param  array<string, mixed>  $over  Members that replace the defaults
     * @return array<string, mixed> The body of `PUT account/password`
     */
    private function newPassword(array $account, array $over = []): array
    {
        return $over + [
            'kdf' => ['m' => 262144, 't' => 3, 'p' => 4],
            'auth_key' => $this->bytes(),
            'password_slot' => $this->bytes(73),
            'name' => 'Home Mac',
        ];
    }

    /**
     * Builds a storage item as a Mac writes it.
     *
     * @param  int  $revision  The revision the Mac names
     * @param  bool  $deleted  Whether it is a tombstone
     * @return array<string, mixed> The body of `PUT vault/items/{uuid}`
     */
    private function storage(int $revision = 1, bool $deleted = false): array
    {
        return ['kind' => 'storage', 'revision' => $revision, 'deleted' => $deleted, 'ciphertext' => $this->bytes(553)];
    }

    public function test_every_example_file_says_what_the_server_says_now(): void
    {
        $this->contract = new Contract;

        $this->healthAndVersions();
        $this->registration();
        $this->signingIn();
        $this->recovery();
        $this->passwords();
        $this->vault();
        $this->google();
        $this->approvals();
        $this->github();

        $directory = base_path('tests/contract');
        $files = $this->contract->files();

        if (getenv('RECORD_CONTRACT') === '1') {
            array_map('unlink', glob("$directory/*.json") ?: []);

            foreach ($files as $name => $content) {
                file_put_contents("$directory/$name", $content);
            }
        }

        $onDisk = array_map(fn (string $path) => (string) file_get_contents($path), array_column(array_map(fn ($p) => [basename($p), $p], glob("$directory/*.json") ?: []), 1, 0));
        ksort($onDisk);

        $this->assertSame(array_keys($files), array_keys($onDisk), 'The example files are not the endpoints there are; run with RECORD_CONTRACT=1.');

        foreach ($files as $name => $content) {
            $this->assertSame($content, $onDisk[$name], "$name differs from what the server says; run with RECORD_CONTRACT=1 if the change is intended.");
        }
    }

    /**
     * Records and checks the examples of the health and version endpoints.
     */
    private function healthAndVersions(): void
    {
        $this->api('GET', 'health')->assertOk();
        $this->example('GET health', 'success');

        file_put_contents(config('rckeep.commit_file'), "0123456789abcdef0123456789abcdef01234567\n");
        $this->api('GET', 'health')->assertOk();
        $this->example('GET health', 'success_with_commit');
        unlink(config('rckeep.commit_file'));

        $this->clientVersion = '0.0.1';
        $this->api('GET', 'health')->assertOk();
        $this->example('GET health', 'success_for_an_old_client');
        $this->api('POST', 'auth/params', ['email' => 'a@example.test'])->assertStatus(426);
        $this->example('POST auth/params', 'upgrade_required');
        $this->clientVersion = '0.3.0';

        $this->api('POST', 'auth/params', ['email' => 'nobody@example.test'])->assertOk();
        $this->example('POST auth/params', 'success_unknown_email_looks_like_a_real_one');
        $this->api('POST', 'auth/params', ['email' => 'not an email'])->assertStatus(422);
        $this->example('POST auth/params', 'validation_failed');
        $form = $this->call('POST', '/v1/auth/params', [], [], [], ['HTTP_USER_AGENT' => 'Rckeep/0.3.0', 'HTTP_ACCEPT' => 'application/json', 'CONTENT_TYPE' => 'application/x-www-form-urlencoded'], 'email=a%40example.test')->assertStatus(415);
        $this->lastCall = ['headers' => ['User-Agent' => 'Rckeep/0.3.0'], 'body' => [], 'response' => $form];
        $this->example('POST auth/params', 'unsupported_media_type');
    }

    /**
     * Records and checks the examples of the registration endpoints.
     */
    private function registration(): void
    {
        config(['rckeep.registration.open' => false, 'rckeep.registration.emails' => ['owner@example.test']]);
        $handle = $this->startRegistration('owner@example.test');
        $this->example('POST auth/register/start', 'success');
        $this->api('POST', 'auth/register/start', ['email' => 'unlisted@example.test'])->assertOk();
        $this->example('POST auth/register/start', 'success_for_an_address_that_may_not_register');
        $this->api('POST', 'auth/register/start', ['email' => 'nope'])->assertStatus(422);
        $this->example('POST auth/register/start', 'validation_failed');
        foreach (range(1, 5) as $ignored) {
            $this->api('POST', 'auth/register/start', ['email' => 'busy@example.test']);
        }
        $this->api('POST', 'auth/register/start', ['email' => 'busy@example.test'])->assertStatus(429);
        $this->example('POST auth/register/start', 'too_many_attempts');

        $code = $this->codeFor('owner@example.test');
        $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $code === '00000000' ? '11111111' : '00000000'])->assertStatus(403);
        $this->example('POST auth/register/verify', 'invalid_code');
        $grant = $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $code])->assertOk()->json('grant');
        $this->example('POST auth/register/verify', 'success');

        $second = $this->grantFor('owner@example.test');
        $secrets = $this->secrets('owner@example.test');
        $body = $this->registrationBody($secrets, $grant);
        $this->api('POST', 'auth/register', ['kdf' => ['m' => 1] + $secrets['kdf']] + $body)->assertStatus(422);
        $this->example('POST auth/register', 'validation_failed');
        $this->api('POST', 'auth/register', $body)->assertCreated();
        $this->example('POST auth/register', 'success');
        $this->api('POST', 'auth/register', $body)->assertCreated();
        $this->example('POST auth/register', 'success_when_repeated_after_a_lost_answer');
        $this->api('POST', 'auth/register', ['auth_key' => $this->bytes()] + $body)->assertStatus(403);
        $this->example('POST auth/register', 'invalid_grant');

        $this->api('POST', 'auth/register', $this->registrationBody($this->secrets('owner@example.test'), $second))->assertStatus(409);
        $this->example('POST auth/register', 'account_exists');

        $this->standInGoogle(['email' => 'g@gmail.com', 'sub' => 'sub-registration']);
        config(['rckeep.registration.open' => true]);
        $grant = $this->api('POST', 'auth/google', $this->googleBody())->assertOk()->json('grant');
        $google = $this->registrationBody($this->secrets('ignored@example.test'), $grant);
        unset($google['kdf'], $google['auth_key'], $google['password_slot']);
        $this->api('POST', 'auth/register', $google)->assertCreated();
        $this->example('POST auth/register', 'success_for_an_account_made_with_google');
    }

    /**
     * Records and checks the examples of the sign-in endpoints.
     */
    private function signingIn(): void
    {
        config(['rckeep.registration.open' => true]);
        $account = $this->createAccount('mac@example.test');

        $this->api('POST', 'auth/login', ['email' => 'mac@example.test', 'auth_key' => $this->bytes()])->assertStatus(403);
        $this->example('POST auth/login', 'invalid_credentials');
        $this->api('POST', 'auth/login', ['email' => 'mac@example.test', 'auth_key' => 'short'])->assertStatus(422);
        $this->example('POST auth/login', 'validation_failed');
        $challenge = $this->api('POST', 'auth/login', ['email' => 'mac@example.test', 'auth_key' => $account['auth_key']])->assertOk()->json('challenge');
        $this->example('POST auth/login', 'success');

        $code = $this->codeFor('mac@example.test');
        $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $code === '00000000' ? '11111111' : '00000000'])->assertStatus(403);
        $this->example('POST auth/login/verify', 'invalid_code');
        $second = $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $code, 'name' => 'Home Mac'])->assertOk()->json('token');
        $this->example('POST auth/login/verify', 'success');

        $this->api('POST', 'auth/params', ['email' => 'mac@example.test'])->assertOk();
        $this->example('POST auth/params', 'success');

        $this->api('POST', 'auth/logout-others', token: $second)->assertOk();
        $this->example('POST auth/logout-others', 'success');
        $this->api('POST', 'auth/logout-others')->assertStatus(401);
        $this->example('POST auth/logout-others', 'unauthenticated');
        $this->api('POST', 'auth/logout', token: $second)->assertOk();
        $this->example('POST auth/logout', 'success');
        $this->api('POST', 'auth/logout', token: $second)->assertStatus(401);
        $this->example('POST auth/logout', 'unauthenticated');

        config(['rckeep.throttle.email_address.max' => 1]);
        $this->api('POST', 'auth/login', ['email' => 'spray@example.test', 'auth_key' => $this->bytes()])->assertStatus(403);
        $this->api('POST', 'auth/login', ['email' => 'spray@example.test', 'auth_key' => $this->bytes()])->assertStatus(429);
        $this->example('POST auth/login', 'too_many_attempts');
        config(['rckeep.throttle.email_address.max' => 10]);
    }

    /**
     * Records and checks the examples of the recovery endpoints.
     */
    private function recovery(): void
    {
        $account = $this->createAccount('lost@example.test');

        $this->api('POST', 'auth/recover', ['email' => 'lost@example.test', 'rec_auth' => $this->bytes()])->assertStatus(403);
        $this->example('POST auth/recover', 'invalid_credentials');
        $challenge = $this->api('POST', 'auth/recover', ['email' => 'lost@example.test', 'rec_auth' => $account['rec_auth']])->assertOk()->json('challenge');
        $this->example('POST auth/recover', 'success');

        $code = $this->codeFor('lost@example.test');
        $this->api('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $code === '00000000' ? '11111111' : '00000000'])->assertStatus(403);
        $this->example('POST auth/recover/verify', 'invalid_code');
        $grant = $this->api('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $code])->assertOk()->json('grant');
        $this->example('POST auth/recover/verify', 'success');

        $this->api('PUT', 'account/password', $this->newPassword($account, ['grant' => $grant]))->assertOk();
        $this->example('PUT account/password', 'success_with_a_recovery_grant');
        $this->api('PUT', 'account/password', $this->newPassword($account, ['grant' => $grant]))->assertStatus(403);
        $this->example('PUT account/password', 'invalid_grant');
    }

    /**
     * Records and checks the examples of the password endpoints.
     */
    private function passwords(): void
    {
        $account = $this->createAccount('change@example.test');

        $new = $this->api('PUT', 'account/password', $this->newPassword($account, ['current_auth_key' => $account['auth_key']]), $account['token'])->assertOk()->json('token');
        $this->example('PUT account/password', 'success_with_a_session');
        $this->api('PUT', 'account/password', $this->newPassword($account, ['current_auth_key' => $this->bytes()]), $new)->assertStatus(403);
        $this->example('PUT account/password', 'invalid_credentials');
        $this->api('PUT', 'account/password', $this->newPassword($account, ['current_auth_key' => $account['auth_key']]))->assertStatus(401);
        $this->example('PUT account/password', 'unauthenticated');
        $this->api('PUT', 'account/password', ['kdf' => ['m' => 1]], $new)->assertStatus(422);
        $this->example('PUT account/password', 'validation_failed');
    }

    /**
     * Records and checks the examples of the vault endpoints.
     */
    private function vault(): void
    {
        $account = $this->createAccount('vault@example.test');
        $id = (string) Str::uuid();

        $this->api('GET', 'vault')->assertStatus(401);
        $this->example('GET vault', 'unauthenticated');
        $this->api('GET', 'vault', token: $account['token'])->assertOk();
        $this->example('GET vault', 'success');

        // The vault lists items by creation time, so each is created a second after the one before.
        $this->travel(1)->second();
        $this->api('PUT', "vault/items/$id", $this->storage(), $account['token'], ['If-None-Match' => '*'])->assertCreated();
        $this->example('PUT vault/items/{uuid}', 'created');
        $this->api('PUT', "vault/items/$id", $this->storage(2), $account['token'], ['If-Match' => '1'])->assertOk();
        $this->example('PUT vault/items/{uuid}', 'updated');
        $this->api('PUT', "vault/items/$id", $this->storage(3), $account['token'], ['If-Match' => '1'])->assertStatus(412);
        $this->example('PUT vault/items/{uuid}', 'revision_conflict');
        $this->api('PUT', "vault/items/$id", $this->storage(2), $account['token'], ['If-None-Match' => '*'])->assertStatus(412);
        $this->example('PUT vault/items/{uuid}', 'revision_conflict_on_create');
        $this->api('PUT', "vault/items/$id", $this->storage(2), $account['token'], ['If-Match' => '2'])->assertStatus(422);
        $this->example('PUT vault/items/{uuid}', 'revision_not_higher');
        $this->api('PUT', "vault/items/$id", $this->storage(9), $account['token'])->assertStatus(422);
        $this->example('PUT vault/items/{uuid}', 'precondition_required');
        $this->api('PUT', 'vault/items/'.Str::uuid(), $this->storage(), $account['token'], ['If-None-Match' => '*'])->assertStatus(409);
        $this->example('PUT vault/items/{uuid}', 'storage_limit');
        $this->api('PUT', 'vault/items/'.Str::uuid(), $this->storage(5), $account['token'], ['If-Match' => '4'])->assertStatus(404);
        $this->example('PUT vault/items/{uuid}', 'not_found');
        $this->api('PUT', "vault/items/$id", $this->storage(3, true), $account['token'], ['If-Match' => '2'])->assertOk();
        $this->example('PUT vault/items/{uuid}', 'removed_as_a_tombstone');
        $this->api('PUT', 'vault/items/'.Str::uuid(), ['kind' => 'phrase'] + $this->storage(), $account['token'], ['If-None-Match' => '*'])->assertStatus(409);
        $this->example('PUT vault/items/{uuid}', 'phrase_exists');
        $this->api('PUT', "vault/items/$id", ['ciphertext' => 'x'] + $this->storage(4), $account['token'], ['If-Match' => '3'])->assertStatus(422);
        $this->example('PUT vault/items/{uuid}', 'validation_failed');
        $this->api('PUT', "vault/items/$id", $this->storage(), null, ['If-Match' => '3'])->assertStatus(401);
        $this->example('PUT vault/items/{uuid}', 'unauthenticated');
        config(['rckeep.max_items' => 3]);
        $this->travel(1)->second();
        $this->api('PUT', 'vault/items/'.Str::uuid(), $this->storage(1, true), $account['token'], ['If-None-Match' => '*'])->assertCreated();
        $this->api('PUT', 'vault/items/'.Str::uuid(), $this->storage(1, true), $account['token'], ['If-None-Match' => '*'])->assertStatus(409);
        $this->example('PUT vault/items/{uuid}', 'item_limit');
        $this->api('GET', 'vault', token: $account['token'])->assertOk();
        $this->example('GET vault', 'success_with_a_tombstone');
        config(['rckeep.max_items' => 200]);
    }

    /**
     * Records and checks the examples of the Google endpoints.
     */
    private function google(): void
    {
        $this->api('GET', 'auth/google')->assertOk();
        $this->example('GET auth/google', 'success');
        $this->standInGoogle(['email' => 'g2@gmail.com', 'sub' => 'sub-two']);
        $this->api('POST', 'auth/google', $this->googleBody())->assertOk();
        $this->example('POST auth/google', 'registration');

        $this->standInGoogle(['email' => 'g3@own-domain.example', 'sub' => 'sub-three']);
        $pending = $this->api('POST', 'auth/google', $this->googleBody())->assertOk()->json('handle');
        $this->example('POST auth/google', 'pending');
        $this->api('POST', 'auth/register/verify', ['handle' => $pending, 'code' => $this->codeFor('g3@own-domain.example')])->assertOk();
        $this->example('POST auth/register/verify', 'success_with_a_pending_handle');

        $account = $this->createAccount('g4@gmail.com');
        $this->standInGoogle(['email' => 'g4@gmail.com', 'sub' => 'sub-four']);
        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403);
        $this->example('POST auth/google', 'address_has_account');

        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $this->bytes()]), $account['token'])->assertStatus(403);
        $this->example('PUT account/google', 'invalid_credentials');
        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertOk();
        $this->example('PUT account/google', 'success');
        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertStatus(409);
        $this->example('PUT account/google', 'google_connected');
        $other = $this->createAccount('g5@example.test');
        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $other['auth_key']]), $other['token'])->assertStatus(409);
        $this->example('PUT account/google', 'google_in_use');

        $this->api('POST', 'auth/google', $this->googleBody())->assertOk();
        $this->example('POST auth/google', 'challenge');

        $this->api('DELETE', 'account/google', ['current_auth_key' => $this->bytes()], $account['token'])->assertStatus(403);
        $this->example('DELETE account/google', 'invalid_credentials');
        $this->api('DELETE', 'account/google', ['current_auth_key' => $account['auth_key']], $account['token'])->assertOk();
        $this->example('DELETE account/google', 'success');
        $this->api('DELETE', 'account/google', ['current_auth_key' => $account['auth_key']], $account['token'])->assertStatus(409);
        $this->example('DELETE account/google', 'google_not_connected');

        config(['rckeep.registration.open' => false, 'rckeep.registration.emails' => []]);
        $this->standInGoogle(['email' => 'g6@gmail.com', 'sub' => 'sub-six']);
        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403);
        $this->example('POST auth/google', 'registration_closed');
        config(['rckeep.registration.open' => true]);

        $this->standInGoogle(['aud' => 'another-client']);
        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403);
        $this->example('POST auth/google', 'google_token_invalid');
        $this->standInGoogle(status: 400);
        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403);
        $this->example('POST auth/google', 'google_refused');
        Http::swap(new HttpFactory);
        Http::preventStrayRequests();
        Http::fake([config('services.google.token_url') => fn () => throw new ConnectionException('down')]);
        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(503);
        $this->example('POST auth/google', 'google_unreachable');
        $this->standInGoogle();
        $this->api('POST', 'auth/google', $this->googleBody(['redirect' => 'https://evil.example/cb']))->assertStatus(422);
        $this->example('POST auth/google', 'invalid_redirect');
        $this->api('POST', 'auth/google', ['code' => 'x'])->assertStatus(422);
        $this->example('POST auth/google', 'validation_failed');
        config(['services.google.client_id' => null]);
        $this->api('GET', 'auth/google')->assertOk();
        $this->example('GET auth/google', 'success_when_google_is_not_set_up');
        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(404);
        $this->example('POST auth/google', 'google_not_configured');
        config(['services.google.client_id' => 'test-client.apps.googleusercontent.com']);
    }

    /**
     * Records and checks the examples of the GitHub endpoints.
     */
    private function github(): void
    {
        $this->api('GET', 'auth/github')->assertOk();
        $this->example('GET auth/github', 'success');

        $this->standInGitHub(['id' => 5001, 'emails' => [['email' => 'h1@own-domain.example', 'primary' => true, 'verified' => true]]]);
        $this->api('POST', 'auth/github', $this->githubBody())->assertOk();
        $this->example('POST auth/github', 'pending');

        $account = $this->createAccount('h2@example.test');
        $other = $this->createAccount('h3@example.test');
        $this->standInGitHub(['id' => 5002]);
        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $this->bytes()]), $account['token'])->assertStatus(403);
        $this->example('PUT account/github', 'invalid_credentials');
        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertOk();
        $this->example('PUT account/github', 'success');
        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertStatus(409);
        $this->example('PUT account/github', 'github_connected');
        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $other['auth_key']]), $other['token'])->assertStatus(409);
        $this->example('PUT account/github', 'github_in_use');

        $challenge = $this->api('POST', 'auth/github', $this->githubBody())->assertOk()->json();
        $this->example('POST auth/github', 'challenge');
        $poll = ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'appr_auth' => $this->sixWords()['appr_auth']];
        $this->api('POST', 'auth/github/result', $poll)->assertOk();
        $this->example('POST auth/github/result', 'waiting');
        $this->api('POST', 'auth/github/result', ['secret' => $this->bytes()] + $poll)->assertStatus(403);
        $this->example('POST auth/github/result', 'invalid_challenge');
        $body = ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret']];
        $this->api('POST', 'auth/github/recover', $body + ['rec_auth' => $this->bytes()])->assertStatus(403);
        $this->example('POST auth/github/recover', 'invalid_credentials');
        $this->api('POST', 'auth/github/recover', $body + ['rec_auth' => $account['rec_auth']])->assertOk();
        $this->example('POST auth/github/recover', 'success');
        $this->api('POST', 'auth/github/recover', $body + ['rec_auth' => $account['rec_auth']])->assertStatus(403);
        $this->example('POST auth/github/recover', 'invalid_challenge');

        $this->api('DELETE', 'account/github', ['current_auth_key' => $this->bytes()], $account['token'])->assertStatus(403);
        $this->example('DELETE account/github', 'invalid_credentials');
        $this->api('DELETE', 'account/github', ['current_auth_key' => $account['auth_key']], $account['token'])->assertOk();
        $this->example('DELETE account/github', 'success');
        $this->api('DELETE', 'account/github', ['current_auth_key' => $account['auth_key']], $account['token'])->assertStatus(409);
        $this->example('DELETE account/github', 'github_not_connected');

        $this->standInGitHub(['origin' => 'https://another-server.example']);
        $this->api('POST', 'auth/github', $this->githubBody())->assertStatus(403);
        $this->example('POST auth/github', 'github_refused');
        $this->standInGitHub(['emails' => []]);
        $this->api('POST', 'auth/github', $this->githubBody())->assertStatus(403);
        $this->example('POST auth/github', 'github_no_email');
        $this->standInGitHub(['token' => fn () => throw new ConnectionException('down')]);
        $this->api('POST', 'auth/github', $this->githubBody())->assertStatus(503);
        $this->example('POST auth/github', 'github_unreachable');
        $this->standInGitHub();
        $this->api('POST', 'auth/github', $this->githubBody(['redirect' => 'https://evil.example/cb']))->assertStatus(422);
        $this->example('POST auth/github', 'invalid_redirect');
        $this->api('POST', 'auth/github', ['code' => 'x'])->assertStatus(422);
        $this->example('POST auth/github', 'validation_failed');
        config(['services.github.client_id' => null]);
        $this->api('GET', 'auth/github')->assertOk();
        $this->example('GET auth/github', 'success_when_github_is_not_set_up');
        $this->api('POST', 'auth/github', $this->githubBody())->assertStatus(404);
        $this->example('POST auth/github', 'github_not_configured');
        config(['services.github.client_id' => 'test-github-client']);
    }

    /**
     * Records and checks the examples of the approval endpoints.
     */
    private function approvals(): void
    {
        $account = $this->createGoogleAccount('owner@gmail.com', 'google-sub-approvals');
        $this->standInGoogle(['sub' => 'google-sub-approvals', 'email' => 'owner@gmail.com']);
        $challenge = $this->api('POST', 'auth/google', $this->googleBody())->assertOk()->json();
        $words = $this->sixWords();
        $poll = ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'appr_auth' => $words['appr_auth']];

        $this->api('GET', 'auth/approvals')->assertStatus(401);
        $this->example('GET auth/approvals', 'unauthenticated');
        $this->api('GET', 'auth/approvals', token: $account['token'])->assertOk();
        $this->example('GET auth/approvals', 'success');
        $this->api('POST', 'auth/google/result', $poll)->assertOk();
        $this->example('POST auth/google/result', 'waiting');
        $this->api('POST', 'auth/google/result', ['secret' => $this->bytes()] + $poll)->assertStatus(403);
        $this->example('POST auth/google/result', 'invalid_challenge');

        $answer = ['ciphertext' => $this->bytes(73), 'proof_hash' => $this->sixWords()['proof_hash']];
        $this->api('PUT', 'auth/approvals/'.Str::uuid(), $answer, $account['token'])->assertStatus(404);
        $this->example('PUT auth/approvals/{id}', 'not_found');
        $this->api('PUT', 'auth/approvals/'.$challenge['challenge'], $answer, $account['token'])->assertOk();
        $this->example('PUT auth/approvals/{id}', 'success');
        $this->api('PUT', 'auth/approvals/'.$challenge['challenge'], $answer, $account['token'])->assertStatus(409);
        $this->example('PUT auth/approvals/{id}', 'already_answered');
        $this->api('POST', 'auth/google/result', $poll)->assertOk()->assertJsonPath('mismatch', true);
        $this->example('POST auth/google/result', 'waiting_after_words_that_did_not_match');
        $this->api('GET', 'auth/approvals', token: $account['token'])->assertOk();
        $this->example('GET auth/approvals', 'success_with_a_mismatch');

        $this->api('PUT', 'auth/approvals/'.$challenge['challenge'], ['proof_hash' => $words['proof_hash']] + $answer, $account['token'])->assertOk();
        $this->api('GET', 'auth/approvals', token: $account['token'])->assertOk()->assertJsonPath('approvals.0.state', 'answered');
        $this->example('GET auth/approvals', 'success_with_an_answered_request');
        $this->api('POST', 'auth/google/result', $poll)->assertOk()->assertJsonPath('state', 'approved');
        $this->example('POST auth/google/result', 'approved');
        $this->api('GET', 'auth/approvals', token: $account['token'])->assertOk()->assertJsonPath('approvals.0.state', 'taken');
        $this->example('GET auth/approvals', 'success_with_a_taken_request');

        $denied = $this->api('POST', 'auth/google', $this->googleBody())->json();
        $this->api('DELETE', 'auth/approvals/'.$denied['challenge'], token: $account['token'])->assertOk();
        $this->example('DELETE auth/approvals/{id}', 'success');
        $this->api('DELETE', 'auth/approvals/'.$denied['challenge'], token: $account['token'])->assertStatus(409);
        $this->example('DELETE auth/approvals/{id}', 'already_answered');
        $this->api('DELETE', 'auth/approvals/'.Str::uuid(), token: $account['token'])->assertStatus(404);
        $this->example('DELETE auth/approvals/{id}', 'not_found');
        $this->api('POST', 'auth/google/result', ['challenge' => $denied['challenge'], 'secret' => $denied['secret'], 'appr_auth' => $words['appr_auth']])->assertOk();
        $this->example('POST auth/google/result', 'ended');

        $recover = $this->api('POST', 'auth/google', $this->googleBody())->json();
        $body = ['challenge' => $recover['challenge'], 'secret' => $recover['secret']];
        $this->api('POST', 'auth/google/recover', $body + ['rec_auth' => $this->bytes()])->assertStatus(403);
        $this->example('POST auth/google/recover', 'invalid_credentials');
        $this->api('POST', 'auth/google/recover', $body + ['rec_auth' => $account['rec_auth']])->assertOk();
        $this->example('POST auth/google/recover', 'success');
        $this->api('POST', 'auth/google/recover', $body + ['rec_auth' => $account['rec_auth']])->assertStatus(403);
        $this->example('POST auth/google/recover', 'invalid_challenge');
        $failed = $this->api('POST', 'auth/google', $this->googleBody())->json();
        foreach (range(1, 5) as $ignored) {
            $this->api('PUT', 'auth/approvals/'.$failed['challenge'], $answer, $account['token'])->assertOk();
            $this->api('POST', 'auth/google/result', ['challenge' => $failed['challenge'], 'secret' => $failed['secret'], 'appr_auth' => $words['appr_auth']])->assertOk();
        }
        $this->api('GET', 'auth/approvals', token: $account['token'])->assertOk()->assertJsonPath('approvals.1.state', 'failed');
        $this->example('GET auth/approvals', 'success_with_a_failed_request');
        $this->assertSame(1, Account::query()->where('email', 'owner@gmail.com')->count());
    }
}
