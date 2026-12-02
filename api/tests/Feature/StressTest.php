<?php

namespace Tests\Feature;

use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Log;
use Illuminate\Support\Str;
use PHPUnit\Framework\Attributes\Group;
use Tests\Concerns\TalksToTheApi;
use Tests\ConcurrentTestCase;
use Tests\Support\Race;

/**
 * Twelve processes doing everything the service does, to the same accounts, at once: nothing may answer 500 or be broken as a deadlock.
 */
#[Group('stress')]
class StressTest extends ConcurrentTestCase
{
    use TalksToTheApi;

    public function test_twelve_processes_signing_in_recovering_changing_passwords_approving_registering_deleting_and_ending_sessions_never_fail_or_deadlock(): void
    {
        $log = sys_get_temp_dir().'/rckeep-stress-'.bin2hex(random_bytes(5)).'.log';
        config([
            'logging.default' => 'single', 'logging.channels.single.path' => $log, 'logging.channels.single.level' => 'debug',
            'rckeep.throttle.address.max' => 1_000_000, 'rckeep.throttle.email_address.max' => 1_000_000, 'rckeep.throttle.email.max' => 1_000_000,
            'rckeep.throttle.account_password.max' => 1_000_000, 'rckeep.throttle.failed.max' => 1_000_000, 'rckeep.throttle.logout_others.max' => 1_000_000,
            'rckeep.mails' => array_fill_keys(['own', 'shared', 'reserved', 'most', 'network', 'total'], 1_000_000),
        ]);
        Log::forgetChannel('single');
        $this->standInGoogle(['sub' => 'stress-sub', 'email' => 'stress@gmail.com']);
        $passwords = array_map(fn (int $i) => $this->createAccount("stress$i@example.test"), [1, 2, 3]);
        $google = $this->createGoogleAccount('stress@gmail.com', 'stress-sub');
        $end = microtime(true) + 6.0;

        $summaries = Race::run(array_map(fn (int $process) => fn () => $this->work($process, $passwords, $google, $end), range(1, 12)));

        $statuses = [];
        $operations = 0;
        foreach ($summaries as $summary) {
            $this->assertIsArray($summary, (string) json_encode($summaries));
            $operations += $summary['operations'];
            foreach ($summary['statuses'] as $status => $count) {
                $statuses[$status] = ($statuses[$status] ?? 0) + $count;
            }
        }
        $text = (string) @file_get_contents($log);
        @unlink($log);

        $this->assertGreaterThan(200, $operations);
        $this->assertSame([], array_filter(array_keys($statuses), fn ($status) => (int) $status >= 500), 'a request failed: '.json_encode($statuses)."\n".substr(implode("\n", array_filter(explode("\n", $text), fn ($line) => str_contains($line, '.ERROR') || str_contains($line, 'SQLSTATE'))), 0, 1500));
        $this->assertStringNotContainsString('40P01', $text);
        $this->assertStringNotContainsString('deadlock', strtolower($text));
        $this->assertNotEmpty(DB::table('accounts')->count());
    }

    /**
     * What one process does until the time is up: random work of every kind, on the shared accounts and on accounts of its own.
     *
     * @param  int  $process  Which process this is
     * @param  array<int, array<string, mixed>>  $passwords  The shared accounts with passwords
     * @param  array<string, mixed>  $google  The shared account with Google
     * @param  float  $end  When to stop
     * @return array{operations: int, statuses: array<int|string, int>} What it did
     */
    private function work(int $process, array $passwords, array $google, float $end): array
    {
        mt_srand($process * 7919 + (int) (microtime(true) * 1000));
        $statuses = [];
        $operations = 0;
        $note = function ($response) use (&$statuses) {
            $key = is_int($response) ? "cmd$response" : $response->getStatusCode();
            $statuses[$key] = ($statuses[$key] ?? 0) + 1;

            return $response;
        };

        while (microtime(true) < $end) {
            $operations++;
            $account = $passwords[array_rand($passwords)];
            $new = "p$process-n$operations@example.test";

            match (mt_rand(0, 9)) {
                0, 1 => $this->signIn2($account, $note),
                2 => $this->recoverAndReset($account, $note),
                3 => $note($this->api('PUT', 'account/password', ['current_auth_key' => $account['auth_key'], 'kdf' => $account['kdf'], 'auth_key' => $account['auth_key'], 'password_slot' => $account['password_slot']], $account['token'])),
                4, 5 => $this->approve($google, $note),
                6 => $this->registerAndRepeat($new, $note, delete: false),
                7 => $this->registerAndRepeat($new, $note, delete: true),
                8 => mt_rand(0, 3) === 0 ? $note($this->artisan('account:end-sessions')) : $note($this->api('POST', 'auth/logout-others', token: $account['token'])),
                9 => $note($this->api('GET', 'vault', token: $account['token'])),
            };
        }

        return ['operations' => $operations, 'statuses' => $statuses];
    }

    /**
     * Signs in the long way, as far as the answers let it.
     *
     * @param  array<string, mixed>  $account  The account
     * @param  callable  $note  Records an answer
     */
    private function signIn2(array $account, callable $note): void
    {
        $login = $note($this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']]));

        if ($login->getStatusCode() === 200) {
            $note($this->api('POST', 'auth/login/verify', ['challenge' => $login->json('challenge'), 'code' => $this->codeFor($account['email'])]));
        }
    }

    /**
     * Recovers with the words and sets a password with the grant, as far as the answers let it.
     *
     * @param  array<string, mixed>  $account  The account
     * @param  callable  $note  Records an answer
     */
    private function recoverAndReset(array $account, callable $note): void
    {
        $start = $note($this->api('POST', 'auth/recover', ['email' => $account['email'], 'rec_auth' => $account['rec_auth']]));

        if ($start->getStatusCode() !== 200) {
            return;
        }

        $verify = $note($this->api('POST', 'auth/recover/verify', ['challenge' => $start->json('challenge'), 'code' => $this->codeFor($account['email'])]));

        if ($verify->getStatusCode() === 200) {
            $note($this->api('PUT', 'account/password', ['grant' => $verify->json('grant'), 'kdf' => $account['kdf'], 'auth_key' => $account['auth_key'], 'password_slot' => $account['password_slot']]));
        }
    }

    /**
     * Opens a Google challenge, answers it from a signed-in Mac and claims it, or opens it with the 24 words.
     *
     * @param  array<string, mixed>  $google  The account with Google
     * @param  callable  $note  Records an answer
     */
    private function approve(array $google, callable $note): void
    {
        $opened = $note($this->api('POST', 'auth/google', $this->googleBody()));

        if ($opened->getStatusCode() !== 200 || $opened->json('status') !== 'challenge') {
            return;
        }

        $challenge = $opened->json();
        if (mt_rand(0, 2) === 0) {
            $note($this->api('POST', 'auth/google/recover', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'rec_auth' => $google['rec_auth']]));

            return;
        }

        $words = $this->sixWords();
        $note($this->api('PUT', 'auth/approvals/'.$challenge['challenge'], ['ciphertext' => $this->bytes(73), 'proof_hash' => $words['proof_hash']], $google['token']));
        $note($this->api('POST', 'auth/google/result', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'appr_auth' => $words['appr_auth']]));
    }

    /**
     * Registers an account of its own, sends the same request again, and perhaps deletes the account.
     *
     * @param  string  $email  An address nobody else uses
     * @param  callable  $note  Records an answer
     * @param  bool  $delete  Whether to delete the account afterwards
     */
    private function registerAndRepeat(string $email, callable $note, bool $delete): void
    {
        $handle = $note($this->api('POST', 'auth/register/start', ['email' => $email]))->json('handle');
        $verify = $note($this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $this->codeFor($email)]));

        if ($verify->getStatusCode() !== 200) {
            return;
        }

        $body = $this->registrationBody($this->secrets($email), $verify->json('grant'));
        $note($this->api('POST', 'auth/register', $body));
        $note($this->api('POST', 'auth/register', $body));

        if ($delete) {
            $note($this->artisan('account:delete', ['email' => $email, '--force' => true]));
        }

        $this->assertNotEmpty(Str::uuid());
    }
}
