<?php

namespace Tests\Feature;

use App\Models\Account;
use App\Services\Revocations;
use App\Support\ServerKey;
use Closure;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;
use PHPUnit\Framework\Attributes\DataProvider;
use Tests\Concerns\TalksToTheApi;
use Tests\ConcurrentTestCase;
use Tests\Support\CountingServerKey;
use Tests\Support\Race;

/**
 * Every path that makes a session, a reset grant or a Google link, and every revocation, takes the account's row lock
 * first, so none can slip in beside another. Each is held up by a lock taken elsewhere on that row.
 */
class AccountLockTest extends ConcurrentTestCase
{
    use TalksToTheApi;

    /**
     * Runs a job while another process holds the account's row lock and checks that the job waited for it.
     *
     * @param  string  $accountId  The account whose lock is held
     * @param  callable  $job  What the path does; it returns its status, or an exit code for a command
     * @param  string  $path  What is being tested, for the failure message
     * @param  int|string|null  $status  What the job must return once it has waited
     * @param  Closure|null  $probe  Tries to lock, with NOWAIT, a row the path writes after the account's lock; it must still be free while the path waits
     * @param  Closure|null  $during  A change the lock's holder commits meanwhile, which the path must see when it rechecks
     */
    private function assertWaitsForTheAccountLock(string $accountId, callable $job, string $path, int|string|null $status = null, ?Closure $probe = null, ?Closure $during = null): void
    {
        $held = Race::whileLocked($accountId, Closure::fromCallable($job), 1.0, $probe, $during);

        $this->assertGreaterThan(0.6, $held['elapsed'], "$path did not wait for the account's row lock");

        if ($probe !== null) {
            $this->assertTrue($held['free'], "$path touched other rows before it had the account's row lock");
        }

        if ($status !== null) {
            $this->assertSame($status, $held['result'], $path);
        }
    }

    public function test_signing_in_with_a_code_waits_for_the_account_lock(): void
    {
        $account = $this->createAccount();
        $challenge = $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->json('challenge');
        $code = $this->codeFor($account['email']);

        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $code])->getStatusCode(), 'login verify', 200, fn () => DB::select("select id from codes where purpose = 'login' for update nowait"));
    }

    public function test_a_wrong_sign_in_code_waits_for_the_account_lock_too_because_its_try_is_counted_under_it(): void
    {
        $account = $this->createAccount();
        $challenge = $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->json('challenge');
        $code = $this->codeFor($account['email']);
        $wrong = $code === '00000000' ? '11111111' : '00000000';

        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $wrong])->getStatusCode(), 'wrong login code', 403, fn () => DB::select("select id from codes where purpose = 'login' for update nowait"));
    }

    public function test_recovering_with_a_code_waits_for_the_account_lock(): void
    {
        $account = $this->createAccount();
        $challenge = $this->api('POST', 'auth/recover', ['email' => $account['email'], 'rec_auth' => $account['rec_auth']])->json('challenge');
        $code = $this->codeFor($account['email']);

        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $code])->getStatusCode(), 'recover verify', 200, fn () => DB::select("select id from codes where purpose = 'recover' for update nowait"));
    }

    public function test_a_password_change_with_a_grant_waits_for_the_account_lock(): void
    {
        $account = $this->createAccount();
        $challenge = $this->api('POST', 'auth/recover', ['email' => $account['email'], 'rec_auth' => $account['rec_auth']])->json('challenge');
        $grant = $this->api('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $this->codeFor($account['email'])])->json('grant');
        $body = ['grant' => $grant, 'kdf' => $account['kdf'], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)];

        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('PUT', 'account/password', $body)->getStatusCode(), 'password with a grant', 200, fn () => DB::select("select id from grants where kind = 'reset' for update nowait"));
    }

    /**
     * Gets a password reset grant for an account the way the Mac does, and the body that spends it.
     *
     * @param  array<string, mixed>  $account  What `createAccount()` returned
     * @return array<string, mixed> The body of `PUT account/password` that carries the grant
     */
    private function resetBody(array $account): array
    {
        $challenge = $this->api('POST', 'auth/recover', ['email' => $account['email'], 'rec_auth' => $account['rec_auth']])->json('challenge');
        $grant = $this->api('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $this->codeFor($account['email'])])->json('grant');

        return ['grant' => $grant, 'kdf' => $account['kdf'], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)];
    }

    public function test_a_password_change_with_a_grant_is_refused_as_an_invalid_grant_when_the_account_went_while_it_waited_for_the_lock(): void
    {
        $account = $this->createAccount();
        $body = $this->resetBody($account);
        $answer = fn () => ($response = $this->api('PUT', 'account/password', $body))->getStatusCode().' '.$response->json('error');

        $this->assertWaitsForTheAccountLock($account['account_id'], $answer, 'password with a grant, account deleted meanwhile', '403 invalid_grant', during: fn () => Account::query()->findOrFail($account['account_id'])->delete());
    }

    public function test_a_password_change_with_a_grant_is_refused_as_an_invalid_grant_when_it_was_spent_while_it_waited_for_the_lock(): void
    {
        $account = $this->createAccount();
        $body = $this->resetBody($account);
        $answer = fn () => ($response = $this->api('PUT', 'account/password', $body))->getStatusCode().' '.$response->json('error');

        $this->assertWaitsForTheAccountLock($account['account_id'], $answer, 'password with a grant, grant spent meanwhile', '403 invalid_grant', during: fn () => DB::table('grants')->delete());

        $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->assertOk();
    }

    public function test_a_password_change_with_a_session_waits_for_the_account_lock(): void
    {
        $account = $this->createAccount();
        $body = ['current_auth_key' => $account['auth_key'], 'kdf' => $account['kdf'], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)];

        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('PUT', 'account/password', $body, $account['token'])->getStatusCode(), 'password with a session', 200);
    }

    public function test_logging_out_and_logging_out_the_others_wait_for_the_account_lock(): void
    {
        $account = $this->createAccount();
        $second = $this->signIn($account);

        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('POST', 'auth/logout-others', token: $second)->getStatusCode(), 'logout others', 200);
        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('POST', 'auth/logout', token: $second)->getStatusCode(), 'logout', 200);
    }

    public function test_opening_a_google_challenge_for_a_known_identity_waits_for_the_account_lock(): void
    {
        $account = $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $this->standInGoogle();

        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('POST', 'auth/google', $this->googleBody())->getStatusCode(), 'google challenge', 200);
    }

    public function test_answering_and_denying_an_approval_wait_for_the_account_lock(): void
    {
        $account = $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $this->standInGoogle();
        $first = $this->api('POST', 'auth/google', $this->googleBody())->json();
        $second = $this->api('POST', 'auth/google', $this->googleBody())->json();

        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('PUT', 'auth/approvals/'.$first['challenge'], ['ciphertext' => $this->bytes(73), 'proof_hash' => $this->bytes()], $account['token'])->getStatusCode(), 'answer', 200);
        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('DELETE', 'auth/approvals/'.$second['challenge'], token: $account['token'])->getStatusCode(), 'deny', 200);
    }

    public function test_opening_an_approval_with_the_words_or_the_24_words_waits_for_the_account_lock(): void
    {
        $account = $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $this->standInGoogle();
        $approved = $this->api('POST', 'auth/google', $this->googleBody())->json();
        $recovered = $this->api('POST', 'auth/google', $this->googleBody())->json();
        $words = $this->sixWords();
        $this->api('PUT', 'auth/approvals/'.$approved['challenge'], ['ciphertext' => $this->bytes(73), 'proof_hash' => $words['proof_hash']], $account['token'])->assertOk();

        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('POST', 'auth/google/result', ['challenge' => $approved['challenge'], 'secret' => $approved['secret'], 'appr_auth' => $words['appr_auth']])->getStatusCode(), 'approval result', 200);
        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('POST', 'auth/google/recover', ['challenge' => $recovered['challenge'], 'secret' => $recovered['secret'], 'rec_auth' => $account['rec_auth']])->getStatusCode(), 'google recover', 200);
    }

    public function test_connecting_and_disconnecting_google_wait_for_the_account_lock(): void
    {
        $account = $this->createAccount('owner@gmail.com');
        $this->standInGoogle();
        $connect = $this->googleBody(['current_auth_key' => $account['auth_key']]);

        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('PUT', 'account/google', $connect, $account['token'])->getStatusCode(), 'connect', 200);
        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('DELETE', 'account/google', ['current_auth_key' => $account['auth_key']], $account['token'])->getStatusCode(), 'disconnect', 200);
    }

    public function test_ending_sessions_and_deleting_an_account_from_the_console_wait_for_the_account_lock(): void
    {
        $account = $this->createAccount();

        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->artisan('account:end-sessions', ['email' => $account['email']]), 'end sessions', 0);
        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->artisan('account:end-sessions'), 'end every session', 0);
        // The probe needs a session to lock: the commands above ended them all.
        Account::query()->sole()->startSession('Another Mac');
        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->artisan('account:delete', ['email' => $account['email'], '--force' => true]), 'delete', 0, fn () => DB::select('select id from personal_access_tokens for update nowait'));
        $this->assertSame(0, Account::query()->count());
    }

    public function test_a_password_change_by_grant_and_by_session_at_once_never_deadlock_and_leave_one_password(): void
    {
        foreach (range(1, 4) as $round) {
            $account = $this->createAccount("round$round@example.test");
            $challenge = $this->api('POST', 'auth/recover', ['email' => $account['email'], 'rec_auth' => $account['rec_auth']])->json('challenge');
            $grant = $this->api('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $this->codeFor($account['email'])])->json('grant');
            $change = fn (array $over) => $over + ['kdf' => $account['kdf'], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)];

            $answers = Race::run([
                fn () => $this->api('PUT', 'account/password', $change(['grant' => $grant]))->getStatusCode(),
                fn () => $this->api('PUT', 'account/password', $change(['current_auth_key' => $account['auth_key']]), $account['token'])->getStatusCode(),
            ]);

            foreach ($answers as $status) {
                $this->assertContains($status, [200, 401, 403], "round $round: ".json_encode($answers));
            }
            $this->assertContains(200, $answers);
        }
    }

    public function test_many_wrong_guesses_at_one_code_at_once_compare_at_most_five_of_them(): void
    {
        $key = new CountingServerKey((string) config('rckeep.server_key'));
        $this->app->instance(ServerKey::class, $key);
        $handle = $this->startRegistration('owner@example.test');
        $right = $this->codeFor('owner@example.test');
        $key->codeMacs = 0;

        $answers = Race::run(array_map(
            fn (int $i) => fn () => [$this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => sprintf('%08d', ($i * 7919 + (int) $right + 1) % 1000000)])->getStatusCode(), $key->codeMacs],
            range(1, 24),
        ));

        $compared = array_sum(array_map(fn ($answer) => $answer[1], $answers));
        $this->assertLessThanOrEqual(5, $compared, 'more guesses were compared than the code allows tries');
    }

    public function test_the_throttle_counts_atomically_so_concurrent_requests_cannot_pass_the_maximum(): void
    {
        config(['rckeep.throttle.address.max' => 5]);

        $answers = Race::run(array_map(fn (int $i) => fn () => $this->api('POST', 'auth/params', ['email' => "n$i@example.test"])->getStatusCode(), range(1, 14)));

        $statuses = array_count_values($answers);
        $this->assertSame(5, $statuses[200] ?? 0, json_encode($statuses));
        $this->assertSame(9, $statuses[429] ?? 0);
    }

    public function test_wrong_guesses_at_other_challenges_never_refuse_the_right_code_of_one(): void
    {
        $account = $this->createAccount();
        $challenges = [];
        foreach (range(1, 4) as $ignored) {
            $challenges[] = $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->json('challenge');
        }
        $right = $this->codeFor($account['email']);
        $guess = fn (string $challenge, string $code) => fn () => $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $code])->getStatusCode();
        $wrong = $right === '00000001' ? '00000002' : '00000001';
        $owner = (string) array_pop($challenges);

        $answers = Race::run([...array_map(fn (string $challenge) => $guess($challenge, $wrong), array_merge(...array_fill(0, 5, $challenges))), $guess($owner, $right)]);

        $this->assertSame(200, array_pop($answers));
        $this->assertSame([403], array_values(array_unique($answers)));
    }

    public function test_connecting_and_disconnecting_google_recheck_the_session_and_the_password_after_waiting_for_the_lock(): void
    {
        $account = $this->createAccount('owner@gmail.com');
        $this->standInGoogle();
        $connect = $this->googleBody(['current_auth_key' => $account['auth_key']]);

        // The session is ended while the request waits: it is refused, not carried out.
        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('PUT', 'account/google', $connect, $account['token'])->getStatusCode(), 'connect, session ended meanwhile', 401, during: fn () => DB::table('personal_access_tokens')->delete());

        $second = Account::query()->sole()->startSession('Second Mac');
        // The password is changed while the request waits: the old key no longer proves it.
        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('PUT', 'account/google', $connect, $second)->getStatusCode(), 'connect, password changed meanwhile', 403, during: fn () => DB::table('accounts')->update(['password_verifier' => 'changed-meanwhile']));
    }

    public function test_disconnecting_google_rechecks_the_session_after_waiting_for_the_lock(): void
    {
        $account = $this->createAccount('owner@gmail.com');
        $this->standInGoogle();
        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertOk();

        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('DELETE', 'account/google', ['current_auth_key' => $account['auth_key']], $account['token'])->getStatusCode(), 'disconnect, session ended meanwhile', 401, during: fn () => DB::table('personal_access_tokens')->delete());
    }

    public function test_answering_and_denying_an_approval_recheck_the_session_after_waiting_for_the_lock(): void
    {
        $account = $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $this->standInGoogle();
        $challenge = $this->api('POST', 'auth/google', $this->googleBody())->json('challenge');
        $answer = ['ciphertext' => $this->bytes(73), 'proof_hash' => $this->sixWords()['proof_hash']];
        $ended = fn () => DB::table('personal_access_tokens')->delete();

        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('PUT', "auth/approvals/$challenge", $answer, $account['token'])->getStatusCode(), 'answer, session ended meanwhile', 401, during: $ended);
        $second = Account::query()->sole()->startSession('Second Mac');
        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('DELETE', "auth/approvals/$challenge", token: $second)->getStatusCode(), 'denial, session ended meanwhile', 401, during: $ended);

        $row = DB::table('google_challenges')->sole();
        $this->assertSame('waiting', $row->state);
        $this->assertNull($row->answered_by);
    }

    public function test_a_google_challenge_is_refused_for_an_identity_disconnected_while_the_request_waited_for_the_lock(): void
    {
        $account = $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $this->standInGoogle();

        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('POST', 'auth/google', $this->googleBody())->getStatusCode(), 'google challenge, identity disconnected meanwhile', 403, during: fn () => DB::table('accounts')->update(['google_sub' => 'someone-else']));
    }

    public function test_a_sign_in_code_is_refused_when_the_password_was_removed_while_the_request_waited_for_the_lock(): void
    {
        $account = $this->createAccount();
        $this->createGoogleAccount('google@example.test');
        $challenge = $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->json('challenge');
        $code = $this->codeFor($account['email']);
        $this->assertSame(0, DB::table('accounts')->where('email', 'owner@example.test')->whereNull('password_verifier')->count());

        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $code])->getStatusCode(), 'login verify, account deleted meanwhile', 403, during: fn () => DB::table('accounts')->where('id', $account['account_id'])->update(['password_verifier' => null, 'password_slot' => null, 'kdf_m' => null, 'kdf_t' => null, 'kdf_p' => null, 'google_sub' => 'sub-now']));
    }

    /**
     * @return array<string, array{0: string}> The ways an account's sessions and open attempts are ended while a repeated registration waits
     */
    public static function revocations(): array
    {
        return ['log out the other Macs' => ['others'], 'a password change' => ['password'], 'deleting the account' => ['delete']];
    }

    #[DataProvider('revocations')]
    public function test_a_repeated_registration_waits_for_the_account_lock_and_is_refused_when_the_account_was_revoked_meanwhile(string $how): void
    {
        $secrets = $this->secrets('owner@example.test');
        $body = $this->registrationBody($secrets, $this->grantFor('owner@example.test'));
        $this->api('POST', 'auth/register', $body)->assertCreated();
        DB::table('personal_access_tokens')->delete();
        $id = $secrets['account_id'];

        $during = match ($how) {
            'others' => fn () => app(Revocations::class)->endAll(Account::query()->findOrFail($id)),
            'password' => function () use ($id) {
                DB::table('accounts')->where('id', $id)->update(['password_verifier' => 'changed']);
                app(Revocations::class)->endAll(Account::query()->findOrFail($id));
            },
            'delete' => fn () => Account::query()->findOrFail($id)->delete(),
        };

        $this->assertWaitsForTheAccountLock($id, fn () => $this->api('POST', 'auth/register', $body)->getStatusCode(), "repeat after $how", 403, during: $during);
        $this->assertSame(0, DB::table('personal_access_tokens')->count(), 'a session survived the revocation');
    }

    public function test_a_repeated_registration_rechecks_what_it_reads_under_the_lock(): void
    {
        $secrets = $this->secrets('owner@example.test');
        $body = $this->registrationBody($secrets, $this->grantFor('owner@example.test'));
        $this->api('POST', 'auth/register', $body)->assertCreated();

        $this->assertWaitsForTheAccountLock($secrets['account_id'], fn () => $this->api('POST', 'auth/register', $body)->getStatusCode(), 'repeat, recovery key changed meanwhile', 403, during: fn () => DB::table('accounts')->where('id', $secrets['account_id'])->update(['recovery_verifier' => 'changed']));
    }

    public function test_signing_in_does_not_make_a_code_when_the_password_changed_between_the_check_and_the_insert(): void
    {
        $account = $this->createAccount();
        DB::table('codes')->delete();

        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->getStatusCode(), 'login, password changed meanwhile', 403, during: fn () => DB::table('accounts')->where('id', $account['account_id'])->update(['password_verifier' => 'changed']));

        $this->assertSame(0, DB::table('codes')->count(), 'a code was made for a key that no longer opens the account');
    }

    public function test_recovering_does_not_make_a_code_when_the_recovery_key_changed_between_the_check_and_the_insert(): void
    {
        $account = $this->createAccount();
        DB::table('codes')->delete();

        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('POST', 'auth/recover', ['email' => $account['email'], 'rec_auth' => $account['rec_auth']])->getStatusCode(), 'recover, recovery key changed meanwhile', 403, during: fn () => DB::table('accounts')->where('id', $account['account_id'])->update(['recovery_verifier' => 'changed']));

        $this->assertSame(0, DB::table('codes')->count());
    }

    public function test_a_challenge_from_before_log_out_other_macs_is_gone_and_one_asked_for_meanwhile_works(): void
    {
        $account = $this->createAccount();
        $before = $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->json('challenge');
        $beforeCode = $this->codeFor($account['email']);
        $id = $account['account_id'];

        $held = Race::whileLocked($id, fn () => $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->getStatusCode(), 1.0, during: fn () => app(Revocations::class)->endAll(Account::query()->findOrFail($id)));

        $this->assertSame(200, $held['result']);
        $this->assertSame(1, DB::table('codes')->where('purpose', 'login')->count());
        $this->api('POST', 'auth/login/verify', ['challenge' => $before, 'code' => $beforeCode])->assertStatus(403);
    }

    public function test_an_account_registered_while_every_session_is_being_ended_does_not_keep_its_session(): void
    {
        $id = (string) Str::uuid();
        $registering = function () use ($id) {
            DB::table('accounts')->insert(['id' => $id, 'email' => 'new@example.test', 'recovery_verifier' => 'v', 'recovery_slot' => 's', 'google_sub' => 'sub', 'created_at' => now(), 'updated_at' => now()]);
            DB::table('personal_access_tokens')->insert(['tokenable_type' => Account::class, 'tokenable_id' => $id, 'name' => 'Mac', 'token' => hash('sha256', 'x'), 'abilities' => '["*"]', 'created_at' => now(), 'updated_at' => now()]);
        };

        $held = Race::holding($registering, fn () => $this->artisan('account:end-sessions'));

        $this->assertSame(0, $held['result']);
        $this->assertGreaterThan(0.6, $held['elapsed'], 'ending every session did not wait for the account being registered');
        $this->assertSame(0, DB::table('personal_access_tokens')->count(), 'the new account kept its session');
    }

    public function test_a_reset_grant_pointed_at_another_account_in_the_database_does_not_lock_that_account(): void
    {
        $mine = $this->createAccount('mine@example.test');
        $victim = $this->createAccount('victim@example.test');
        $challenge = $this->api('POST', 'auth/recover', ['email' => $mine['email'], 'rec_auth' => $mine['rec_auth']])->json('challenge');
        $grant = $this->api('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $this->codeFor($mine['email'])])->json('grant');
        DB::table('grants')->update(['account_id' => $victim['account_id']]);
        $body = ['grant' => $grant, 'kdf' => $mine['kdf'], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)];

        $held = Race::whileLocked($victim['account_id'], fn () => $this->api('PUT', 'account/password', $body)->getStatusCode(), 1.0);

        $this->assertSame(403, $held['result']);
        $this->assertLessThan(0.5, $held['elapsed'], 'a request with a changed grant waited for the lock of the account it was changed to');
    }

    public function test_a_code_whose_account_is_changed_while_the_request_waits_for_the_lock_opens_neither_account(): void
    {
        $attacker = $this->createAccount('attacker@example.test');
        $victim = $this->createAccount('victim@example.test');

        foreach (['login' => ['auth_key' => $attacker['auth_key']], 'recover' => ['rec_auth' => $attacker['rec_auth']]] as $purpose => $proof) {
            $challenge = $this->api('POST', "auth/$purpose", ['email' => $attacker['email']] + $proof)->json('challenge');
            $code = $this->codeFor($attacker['email']);
            DB::table('codes')->where('purpose', $purpose)->update(['account_id' => $victim['account_id']]);

            $this->assertWaitsForTheAccountLock(
                $victim['account_id'],
                fn () => ($answer = $this->api('POST', "auth/$purpose/verify", ['challenge' => $challenge, 'code' => $code]))->getStatusCode().' '.$answer->json('error'),
                "$purpose verify, code moved back meanwhile",
                '403 invalid_code',
                during: fn () => DB::table('codes')->where('purpose', $purpose)->update(['account_id' => $attacker['account_id']]),
            );
        }
    }

    public function test_a_code_is_not_made_for_an_account_whose_address_changed_while_the_request_waited_for_the_lock(): void
    {
        foreach (['login' => 'auth_key', 'recover' => 'rec_auth'] as $purpose => $secret) {
            $account = $this->createAccount("$purpose@example.test");

            $this->assertWaitsForTheAccountLock(
                $account['account_id'],
                fn () => $this->api('POST', "auth/$purpose", ['email' => $account['email'], $secret => $account[$secret]])->getStatusCode(),
                "$purpose, address changed meanwhile",
                403,
                during: fn () => DB::table('accounts')->where('id', $account['account_id'])->update(['email' => "elsewhere-$purpose@example.test"]),
            );
        }
    }

    public function test_writing_an_item_waits_for_the_account_lock_and_is_refused_when_the_session_was_ended_meanwhile(): void
    {
        $account = $this->createAccount();
        $id = (string) Str::uuid();
        $item = fn (int $revision) => ['kind' => 'storage', 'revision' => $revision, 'deleted' => false, 'ciphertext' => $this->bytes(553)];
        $create = fn () => $this->api('PUT', "vault/items/$id", $item(1), $account['token'], ['If-None-Match' => '*'])->getStatusCode();
        $replace = fn (string $token) => fn () => $this->api('PUT', "vault/items/$id", $item(2), $token, ['If-Match' => '1'])->getStatusCode();
        $ended = fn () => DB::table('personal_access_tokens')->delete();

        $this->assertWaitsForTheAccountLock($account['account_id'], $create, 'create, session ended meanwhile', 401, during: $ended);
        $this->assertSame(0, DB::table('vault_items')->where('id', $id)->count());

        $token = Account::query()->sole()->startSession('Second Mac');
        $this->api('PUT', "vault/items/$id", $item(1), $token, ['If-None-Match' => '*'])->assertCreated();
        $this->assertWaitsForTheAccountLock($account['account_id'], $replace($token), 'replace, session ended meanwhile', 401, during: $ended);
        $this->assertSame(1, (int) DB::table('vault_items')->where('id', $id)->value('revision'));

        $token = Account::query()->sole()->startSession('Third Mac');
        $this->assertWaitsForTheAccountLock($account['account_id'], $replace($token), 'replace', 200);
    }

    public function test_a_session_is_checked_again_for_the_row_it_was_made_for_after_waiting_for_the_lock(): void
    {
        $account = $this->createAccount();

        $this->assertWaitsForTheAccountLock($account['account_id'], fn () => $this->api('POST', 'auth/logout-others', token: $account['token'])->getStatusCode(), 'logout others, another row meanwhile', 401, during: fn () => DB::table('accounts')->update(['nonce' => 'another']));
    }
}
