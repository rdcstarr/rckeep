<?php

namespace Tests\Feature;

use App\Models\Account;
use App\Services\Verifiers;
use App\Support\B64;
use App\Support\ServerKey;
use Illuminate\Http\Client\ConnectionException;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Log;
use Illuminate\Support\Facades\Schema;
use Illuminate\Support\Str;
use RuntimeException;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * Proof that no secret of any endpoint reaches the log or an error body.
 */
class LogCanaryTest extends TestCase
{
    use TalksToTheApi;

    private string $log;

    private string $previousLength;

    /**
     * Points the log at a file of its own, with debug on and traces that would show a string argument.
     */
    protected function setUp(): void
    {
        // Off before the application boots, so what keeps arguments out of a trace is the bootstrap's own setting.
        ini_set('zend.exception_ignore_args', '0');

        parent::setUp();

        $this->log = sys_get_temp_dir().'/rckeep-canary-'.bin2hex(random_bytes(6)).'.log';
        config(['app.debug' => true, 'logging.default' => 'single', 'logging.channels.single.path' => $this->log, 'logging.channels.single.level' => 'debug']);
        Log::forgetChannel('single');

        // A trace shows the first characters of a string argument; make sure it would, so the test proves the rule and not the php.ini.
        $this->previousLength = (string) ini_get('zend.exception_string_param_max_len');
        ini_set('zend.exception_string_param_max_len', '15');
    }

    /**
     * Removes the log file and restores the trace setting.
     */
    protected function tearDown(): void
    {
        ini_set('zend.exception_string_param_max_len', $this->previousLength);
        ini_set('zend.exception_ignore_args', '1');
        @unlink($this->log);

        parent::tearDown();
    }

    /**
     * Makes a secret whose first fifteen characters, all a stack trace keeps of a string, are the marker.
     *
     * @param  string  $marker  One character repeated
     * @param  int  $bytes  How many bytes
     * @return string The secret as base64url
     */
    private function canary(string $marker, int $bytes = 32): string
    {
        return B64::encode(str_repeat($marker, $bytes));
    }

    /**
     * Drives every endpoint with marked secrets, successes and refusals alike, and says what each step must answer.
     */
    private function driveEveryEndpoint(): void
    {
        $this->standInGoogle(['sub' => 'canary-sub', 'email' => 'canary@gmail.com']);

        // Create the account the long way, every secret marked.
        $secrets = $this->secrets('canary@example.test');
        $secrets['auth_key'] = $this->canary('A');
        $secrets['rec_auth'] = $this->canary('B');
        $secrets['password_slot'] = $this->canary('C', 73);
        $secrets['recovery_slot'] = $this->canary('D', 73);
        $secrets['phrase_item']['ciphertext'] = $this->canary('E', 553);
        $this->api('POST', 'auth/params', ['email' => 'canary@example.test'])->assertStatus(200);
        $grant = $this->grantFor('canary@example.test');
        $token = $this->api('POST', 'auth/register', $this->registrationBody($secrets, $grant))->assertStatus(201)->json('token');
        $this->api('POST', 'auth/register', $this->registrationBody($secrets, $grant))->assertStatus(201);

        // Sign in, with a wrong key, a wrong code and the right ones.
        $this->api('POST', 'auth/login', ['email' => 'canary@example.test', 'auth_key' => $this->canary('F')])->assertStatus(403);
        $challenge = $this->api('POST', 'auth/login', ['email' => 'canary@example.test', 'auth_key' => $secrets['auth_key']])->assertStatus(200)->json('challenge');
        $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => '00000000'])->assertStatus(403);
        $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $this->codeFor('canary@example.test'), 'name' => 'Mac'])->assertStatus(200);

        // The vault.
        $item = ['kind' => 'storage', 'revision' => 1, 'deleted' => false, 'ciphertext' => $this->canary('G', 553)];
        $itemId = (string) Str::uuid();
        $this->api('PUT', "vault/items/$itemId", $item, $token, ['If-None-Match' => '*'])->assertStatus(201);
        $this->api('PUT', "vault/items/$itemId", ['revision' => 2, 'ciphertext' => $this->canary('H', 553)] + $item, $token, ['If-Match' => '9'])->assertStatus(422);
        $this->api('GET', 'vault', token: $token)->assertStatus(200);

        // Google: connect, a challenge, an approval, the words, a disconnection.
        $this->api('PUT', 'account/google', $this->googleBody(['verifier' => str_repeat('I', 43), 'nonce' => 'nonce-1', 'current_auth_key' => $secrets['auth_key']]), $token)->assertStatus(200);
        $this->api('GET', 'auth/google')->assertStatus(200);
        $google = $this->api('POST', 'auth/google', $this->googleBody(['code' => 'J-authorization-code-J']))->assertStatus(200)->json();
        $words = ['appr_auth' => $this->canary('K'), 'proof_hash' => $this->canary('L')];
        $this->api('GET', 'auth/approvals', token: $token)->assertStatus(200);
        $this->api('PUT', 'auth/approvals/'.$google['challenge'], ['ciphertext' => $this->canary('M', 73), 'proof_hash' => $words['proof_hash']], $token)->assertStatus(200);
        $this->api('POST', 'auth/google/result', ['challenge' => $google['challenge'], 'secret' => $google['secret'], 'appr_auth' => $words['appr_auth']])->assertStatus(200);
        $this->api('POST', 'auth/google/recover', ['challenge' => $google['challenge'], 'secret' => $google['secret'], 'rec_auth' => $this->canary('N')])->assertStatus(403);
        $this->api('POST', 'auth/google/recover', ['challenge' => $google['challenge'], 'secret' => $google['secret'], 'rec_auth' => $secrets['rec_auth']])->assertStatus(200);
        $this->api('DELETE', 'account/google', ['current_auth_key' => $secrets['auth_key']], $token)->assertStatus(200);

        // GitHub: the same, with a seed in place of the verifier.
        $seed = $this->canary('W');
        $this->standInGitHub(['seed' => $seed]);
        $this->api('PUT', 'account/github', $this->githubBody(['seed' => $seed, 'code' => 'X-authorization-code-X', 'current_auth_key' => $secrets['auth_key']]), $token)->assertStatus(200);
        $this->api('GET', 'auth/github')->assertStatus(200);
        $github = $this->api('POST', 'auth/github', $this->githubBody(['seed' => $seed, 'code' => 'Y-authorization-code-Y']))->assertStatus(200)->json();
        $this->api('POST', 'auth/github/recover', ['challenge' => $github['challenge'], 'secret' => $github['secret'], 'rec_auth' => $this->canary('Z')])->assertStatus(403);
        $this->api('POST', 'auth/github/recover', ['challenge' => $github['challenge'], 'secret' => $github['secret'], 'rec_auth' => $secrets['rec_auth']])->assertStatus(200);
        $this->api('POST', 'auth/github', $this->githubBody(['seed' => str_repeat('a', 43)]))->assertStatus(403);
        $this->api('DELETE', 'account/github', ['current_auth_key' => $secrets['auth_key']], $token)->assertStatus(200);
        $this->api('DELETE', 'auth/approvals/'.Str::uuid(), token: $token)->assertStatus(404);

        // A new password with the session, then recovery with a grant.
        $newKey = $this->canary('O');
        $token = $this->api('PUT', 'account/password', ['current_auth_key' => $secrets['auth_key'], 'kdf' => $secrets['kdf'], 'auth_key' => $newKey, 'password_slot' => $this->canary('P', 73)], $token)->assertStatus(200)->json('token');
        $this->api('PUT', 'account/password', ['current_auth_key' => $this->canary('Q'), 'kdf' => $secrets['kdf'], 'auth_key' => $newKey, 'password_slot' => $this->canary('P', 73)], $token)->assertStatus(403);
        $this->api('POST', 'auth/recover', ['email' => 'canary@example.test', 'rec_auth' => $this->canary('R')])->assertStatus(403);
        $recover = $this->api('POST', 'auth/recover', ['email' => 'canary@example.test', 'rec_auth' => $secrets['rec_auth']])->assertStatus(200)->json('challenge');
        $reset = $this->api('POST', 'auth/recover/verify', ['challenge' => $recover, 'code' => $this->codeFor('canary@example.test')])->assertStatus(200)->json('grant');
        $token = $this->api('PUT', 'account/password', ['grant' => $reset, 'kdf' => $secrets['kdf'], 'auth_key' => $this->canary('S'), 'password_slot' => $this->canary('T', 73)])->assertStatus(200)->json('token');
        $this->api('PUT', 'account/password', ['grant' => $reset, 'kdf' => $secrets['kdf'], 'auth_key' => $this->canary('S'), 'password_slot' => $this->canary('T', 73)])->assertStatus(403);

        $this->api('POST', 'auth/logout-others', token: $token)->assertStatus(200);
        $this->api('POST', 'auth/logout', token: $token)->assertStatus(200);
    }

    public function test_no_secret_of_any_endpoint_reaches_the_log_or_an_error_body(): void
    {
        $this->driveEveryEndpoint();

        $log = (string) @file_get_contents($this->log);
        $failures = implode("\n", $this->failures);
        $this->assertNotEmpty($this->exchanged);
        $this->assertNotEmpty($this->failures);

        foreach (array_unique($this->exchanged) as $secret) {
            foreach ([$secret, substr($secret, 0, 15)] as $needle) {
                $this->assertStringNotContainsString($needle, $log, 'a secret reached the log');
                $this->assertStringNotContainsString($needle, $failures, 'a secret reached an error body');
            }
        }
    }

    public function test_the_github_access_token_reaches_no_log_whether_its_revocation_works_fails_or_the_sign_in_is_refused(): void
    {
        $api = config('services.github.api_url');
        $cases = [
            'revoked' => [],
            'refused by github' => ['revoke' => 500],
            'unreachable' => ['stubs' => ["$api/applications/*" => fn () => throw new ConnectionException('cURL error 28: Operation timed out')]],
            'no address' => ['emails' => []],
            'no user' => ['user' => 500],
        ];

        foreach ($cases as $over) {
            $this->standInGitHub($over);
            $this->api('POST', 'auth/github', $this->githubBody());
        }

        $log = (string) file_get_contents($this->log);
        $this->assertStringContainsString('GitHub did not revoke an access token.', $log);
        $this->assertStringContainsString('GitHub did not answer the revocation of an access token.', $log);
        $this->assertStringNotContainsString(substr(self::GITHUB_TOKEN, 0, 15), $log);
        $this->assertStringNotContainsString(self::GITHUB_TOKEN, implode("\n", $this->failures));
    }

    public function test_an_exception_deep_in_a_request_is_logged_without_the_secrets_in_its_trace_and_rendered_without_detail(): void
    {
        $this->app->bind(Verifiers::class, fn () => new class(app(ServerKey::class)) extends Verifiers
        {
            /**
             * Fails as a service deep in the request would.
             *
             * @param  Account|null  $account  The account asked about
             * @param  string  $authKey  The key the client sent
             * @return bool Never returns
             */
            public function password(?Account $account, string $authKey): bool
            {
                throw new RuntimeException('the hashing service fell over');
            }
        });
        $authKey = $this->canary('U');

        $response = $this->api('POST', 'auth/login', ['email' => 'canary@example.test', 'auth_key' => $authKey]);

        $response->assertStatus(500)->assertExactJson(['error' => 'server_error']);
        $log = (string) file_get_contents($this->log);
        $this->assertStringContainsString('the hashing service fell over', $log);
        $this->assertStringNotContainsString(substr($authKey, 0, 15), $log);
        $this->assertStringNotContainsString($authKey, $response->getContent());
    }

    public function test_a_database_error_is_rendered_without_its_query_even_in_debug_and_logged_without_secrets(): void
    {
        $account = $this->createAccount('canary@example.test');
        Schema::drop('vault_items');

        $response = $this->api('GET', 'vault', token: $account['token']);

        $response->assertStatus(500)->assertExactJson(['error' => 'server_error']);
        $log = (string) file_get_contents($this->log);
        $this->assertStringContainsString('vault_items', $log);
        foreach (['token', 'auth_key', 'rec_auth', 'password_slot', 'recovery_slot'] as $secret) {
            $this->assertStringNotContainsString(substr($account[$secret], 0, 15), $log);
        }
    }

    public function test_a_failed_validation_does_not_echo_what_was_sent(): void
    {
        $secret = $this->canary('V');

        $response = $this->api('POST', 'auth/login', ['email' => 'not-an-email', 'auth_key' => $secret, 'extra' => $secret]);

        $response->assertStatus(422)->assertExactJson(['error' => 'validation_failed']);
        $this->assertStringNotContainsString($secret, (string) @file_get_contents($this->log));
    }

    public function test_the_application_logs_no_request_bodies_by_itself(): void
    {
        $this->api('POST', 'auth/params', ['email' => 'canary@example.test']);

        $this->assertStringNotContainsString('canary@example.test', (string) @file_get_contents($this->log));
        $this->assertSame(0, DB::table('accounts')->count());
    }

    public function test_a_write_that_fails_in_the_database_logs_no_value_it_was_given(): void
    {
        $account = $this->createAccount('canary@example.test');
        $item = ['kind' => 'storage', 'revision' => 1, 'deleted' => false, 'ciphertext' => $this->canary('G', 553)];
        DB::statement('ALTER TABLE vault_items RENAME COLUMN ciphertext TO cipher');

        $this->api('PUT', 'vault/items/'.Str::uuid(), $item, $account['token'], ['If-None-Match' => '*'])->assertStatus(500)->assertExactJson(['error' => 'server_error']);

        $log = (string) file_get_contents($this->log);
        $this->assertStringContainsString('SQLSTATE[42703]', $log);
        $this->assertStringNotContainsString(substr($item['ciphertext'], 0, 15), $log);
        $this->assertStringNotContainsString($item['ciphertext'], $log);
    }

    public function test_a_registration_whose_write_fails_logs_none_of_its_secrets(): void
    {
        $secrets = $this->secrets('canary@example.test');
        $secrets['auth_key'] = $this->canary('A');
        $secrets['rec_auth'] = $this->canary('B');
        $secrets['password_slot'] = $this->canary('C', 73);
        $secrets['recovery_slot'] = $this->canary('D', 73);
        $grant = $this->grantFor('canary@example.test');
        DB::statement('ALTER TABLE accounts RENAME COLUMN recovery_slot TO slot');

        $response = $this->api('POST', 'auth/register', $this->registrationBody($secrets, $grant));

        $response->assertStatus(500)->assertExactJson(['error' => 'server_error']);
        $log = (string) file_get_contents($this->log);
        $this->assertStringContainsString('SQLSTATE[42703]', $log);
        foreach (['auth_key', 'rec_auth', 'password_slot', 'recovery_slot'] as $secret) {
            $this->assertStringNotContainsString(substr($secrets[$secret], 0, 15), $log);
        }
        $this->assertStringNotContainsString($grant, $log);
    }

    public function test_a_password_change_whose_write_fails_logs_none_of_its_secrets(): void
    {
        $account = $this->createAccount('canary@example.test');
        $body = ['current_auth_key' => $account['auth_key'], 'kdf' => $account['kdf'], 'auth_key' => $this->canary('O'), 'password_slot' => $this->canary('P', 73)];
        DB::statement('ALTER TABLE accounts RENAME COLUMN password_slot TO slot');

        $this->api('PUT', 'account/password', $body, $account['token'])->assertStatus(500);

        $log = (string) file_get_contents($this->log);
        $this->assertStringContainsString('SQLSTATE[42703]', $log);
        foreach (['O', 'P'] as $marker) {
            $this->assertStringNotContainsString(substr($this->canary($marker), 0, 15), $log);
        }
    }
}
