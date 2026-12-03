<?php

namespace Tests\ContractHttp;

use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;

/**
 * What a client sees of a running server, over HTTP only. It skips itself unless RCKEEP_API_URL names one, and
 * walks the account flow too when RCKEEP_MAIL_API_URL names a Mailpit that catches the server's mail.
 */
class ContractHttpTest extends TestCase
{
    private Wire $wire;

    /**
     * The examples that do not depend on what the server holds, so any server answers them as the files say.
     */
    private const STATELESS = [
        'post-auth-params.json' => ['upgrade_required', 'validation_failed', 'success_unknown_email_looks_like_a_real_one'],
        'post-auth-register-start.json' => ['validation_failed'],
        'post-auth-register-verify.json' => ['invalid_code'],
        'post-auth-register.json' => ['validation_failed', 'invalid_grant'],
        'post-auth-login.json' => ['validation_failed', 'invalid_credentials'],
        'post-auth-login-verify.json' => ['invalid_code'],
        'post-auth-recover.json' => ['invalid_credentials'],
        'post-auth-recover-verify.json' => ['invalid_code'],
        'post-auth-logout.json' => ['unauthenticated'],
        'post-auth-logout-others.json' => ['unauthenticated'],
        'put-account-password.json' => ['unauthenticated', 'validation_failed', 'invalid_grant'],
        'get-vault.json' => ['unauthenticated'],
        'put-vault-items-uuid.json' => ['unauthenticated'],
        'get-auth-approvals.json' => ['unauthenticated'],
        'post-auth-google.json' => ['validation_failed'],
        'post-auth-google-result.json' => ['invalid_challenge'],
        'post-auth-google-recover.json' => ['invalid_challenge'],
        'post-auth-github.json' => ['validation_failed'],
        'post-auth-github-result.json' => ['invalid_challenge'],
        'post-auth-github-recover.json' => ['invalid_challenge'],
    ];

    /**
     * Skips the test unless a server is named, and binds the client to it.
     */
    protected function setUp(): void
    {
        $base = getenv('RCKEEP_API_URL');

        if ($base === false || $base === '') {
            $this->markTestSkipped('RCKEEP_API_URL names no server.');
        }

        $this->wire = new Wire(rtrim($base, '/'));
    }

    /**
     * Lists the example requests any server answers as the files say.
     *
     * @return array<string, array{0: string, 1: array<string, mixed>}> The endpoint and the example, by file and name
     */
    public static function statelessExamples(): array
    {
        $cases = [];

        foreach (self::STATELESS as $file => $names) {
            $document = json_decode((string) file_get_contents(__DIR__.'/../contract/'.$file), true, flags: JSON_THROW_ON_ERROR);

            foreach ($document['examples'] as $example) {
                if (in_array($example['name'], $names, true)) {
                    $cases["$file: {$example['name']}"] = [$document['endpoint'], $example];
                }
            }
        }

        return $cases;
    }

    public function test_every_stateless_example_is_in_the_files(): void
    {
        $found = array_map(fn (array $case) => $case[1]['name'], array_values(self::statelessExamples()));

        $this->assertCount(array_sum(array_map('count', self::STATELESS)), $found);
    }

    #[DataProvider('statelessExamples')]
    public function test_the_server_answers_an_example_request_as_its_file_says(string $endpoint, array $example): void
    {
        [$method, $path] = explode(' ', $endpoint, 2);
        $path = substr(str_replace(['{uuid}', '{id}'], Wire::uuid(), $path), strlen('/v1/'));
        $request = Wire::materialize($example['request']);

        $answer = $this->wire->send($method, $path, $request['body'] ?? null, $request['headers'] ?? []);

        $this->assertSame($example['response']['status'], $answer['status'], "$endpoint {$example['name']}");
        $this->assertTrue(Wire::matches($example['response']['body'], $answer['json']), "$endpoint {$example['name']}: ".json_encode($answer['json']));

        foreach ($example['response']['headers'] ?? [] as $name => $placeholder) {
            $this->assertTrue(Wire::matches($placeholder, $answer['headers'][strtolower($name)] ?? null), "$endpoint {$example['name']}: header $name");
        }
    }

    public function test_health_gives_the_protocol_as_an_integer_and_a_commit_or_null_to_any_client(): void
    {
        foreach (['Rckeep/0.0.1', 'curl/8', 'Rckeep/9.9.9'] as $agent) {
            $answer = $this->wire->send('GET', 'health', headers: ['User-Agent' => $agent]);

            $this->assertSame(200, $answer['status']);
            $this->assertSame(2, $answer['json']['protocol']);
            $this->assertTrue($answer['json']['commit'] === null || preg_match('/^[0-9a-f]{7,64}$/', $answer['json']['commit']) === 1);
            $this->assertSame(['protocol', 'server', 'commit'], array_keys($answer['json']));
        }
    }

    public function test_a_client_below_the_minimum_or_with_no_version_gets_426_everywhere_but_health(): void
    {
        foreach (['Rckeep/0.0.1', 'curl/8'] as $agent) {
            foreach ([['POST', 'auth/params', ['email' => 'a@example.test']], ['GET', 'vault', null], ['POST', 'auth/login', ['email' => 'a@example.test']]] as [$method, $path, $body]) {
                $answer = $this->wire->send($method, $path, $body, ['User-Agent' => $agent]);

                $this->assertSame(426, $answer['status'], "$method $path as $agent");
                $this->assertSame(['error' => 'upgrade_required'], $answer['json']);
            }
        }
    }

    public function test_the_parameters_of_an_unknown_address_are_stable_and_those_of_any_other(): void
    {
        $email = 'nobody-'.bin2hex(random_bytes(6)).'@example.test';
        $first = $this->wire->send('POST', 'auth/params', ['email' => $email]);
        $second = $this->wire->send('POST', 'auth/params', ['email' => $email]);

        $this->assertSame($first['json'], $second['json']);
        $this->assertSame(['m' => 262144, 't' => 3, 'p' => 4], $first['json']['kdf']);
    }

    public function test_an_error_is_only_ever_a_stable_code(): void
    {
        $answer = $this->wire->send('POST', 'auth/login', ['email' => 'not an email', 'auth_key' => 'x']);

        $this->assertSame(422, $answer['status']);
        $this->assertSame(['error' => 'validation_failed'], $answer['json']);
        $this->assertSame(['error' => 'not_found'], $this->wire->send('GET', 'nowhere')['json']);
    }

    public function test_a_form_encoded_body_is_refused_with_415(): void
    {
        $answer = $this->wire->send('POST', 'auth/params', null, ['Content-Type' => 'application/x-www-form-urlencoded'], 'email=a%40example.test');

        $this->assertSame(415, $answer['status']);
        $this->assertSame(['error' => 'unsupported_media_type'], $answer['json']);
    }

    public function test_a_body_of_thousands_of_members_is_refused_unparsed_on_every_path(): void
    {
        $body = '{'.implode(',', array_map(fn (int $i) => '"'.($i * 65536).'":0', range(1, 16_000))).'}';

        foreach ([['POST', 'auth/params'], ['GET', 'health'], ['GET', 'nowhere']] as [$method, $path]) {
            $answer = $this->wire->send($method, $path, null, ['Content-Type' => 'application/json'], $body);

            $this->assertSame(413, $answer['status'], "$method $path");
            $this->assertSame(['error' => 'payload_too_large'], $answer['json']);
        }
    }

    public function test_a_request_that_is_not_signed_in_is_answered_401_whatever_it_accepts_and_whatever_bearer_it_shows(): void
    {
        foreach (['text/html', '*/*', 'application/json'] as $accept) {
            foreach ([[], ['Authorization' => 'Bearer 99999999999999999999|abcdefghijklmnopqrstuvwxyz']] as $extra) {
                $answer = $this->wire->send('GET', 'vault', null, ['Accept' => $accept] + $extra);

                $this->assertSame(401, $answer['status'], $accept);
                $this->assertSame(['error' => 'unauthenticated'], $answer['json']);
            }
        }
    }

    public function test_an_account_can_be_created_signed_in_to_and_its_vault_written_with_compare_and_swap(): void
    {
        $mail = getenv('RCKEEP_MAIL_API_URL');

        if ($mail === false || $mail === '') {
            $this->markTestSkipped('RCKEEP_MAIL_API_URL names no mail catcher.');
        }

        $flow = new AccountFlow($this->wire, rtrim($mail, '/'));
        $account = $flow->register('flow-'.bin2hex(random_bytes(5)).'@example.test');

        $flow->signInOnAnotherMac($account);
        $flow->writeTheVault($account);
        $flow->changePasswordAndRecover($account);

        $this->assertTrue(true);
    }
}
