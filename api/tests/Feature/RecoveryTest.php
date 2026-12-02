<?php

namespace Tests\Feature;

use App\Models\Account;
use Illuminate\Support\Facades\Mail;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * Forgot password: the words, the mailed code and a grant to set a new password.
 */
class RecoveryTest extends TestCase
{
    use TalksToTheApi;

    /**
     * Runs the recovery up to the grant: the words, then the mailed code.
     *
     * @param  array<string, mixed>  $account  What `createAccount()` returned
     * @return array<string, mixed> The answer of `POST auth/recover/verify`
     */
    private function recover(array $account): array
    {
        $challenge = $this->api('POST', 'auth/recover', ['email' => $account['email'], 'rec_auth' => $account['rec_auth']])->assertOk()->json('challenge');

        return $this->api('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $this->codeFor($account['email'])])->assertOk()->json();
    }

    /**
     * Builds a request that sets a new password, with a grant or with the current key.
     *
     * @param  string  $grant  The recovery grant
     * @param  string|null  $current  The current password's key when a session is used instead
     * @return array<string, mixed> The body of `PUT account/password`
     */
    private function newPassword(string $grant, ?string $current = null): array
    {
        return array_filter([
            'grant' => $current === null ? $grant : null,
            'current_auth_key' => $current,
            'kdf' => ['m' => 262144, 't' => 3, 'p' => 4],
            'auth_key' => $this->bytes(),
            'password_slot' => $this->bytes(73),
            'name' => 'This Mac',
        ]);
    }

    public function test_right_recovery_key_and_code_give_the_recovery_slot_and_a_grant_and_the_password_resets(): void
    {
        $account = $this->createAccount();
        $other = $this->signIn($account);

        $recovered = $this->recover($account);
        $this->assertSame($account['recovery_slot'], $recovered['recovery_slot']);
        $this->assertSame($account['account_id'], $recovered['account_id']);

        $body = $this->newPassword($recovered['grant']);
        $new = $this->api('PUT', 'account/password', $body)->assertOk()->json('token');

        $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->assertStatus(403);
        $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $body['auth_key']])->assertOk();
        $this->api('GET', 'vault', token: $new)->assertOk();
        $this->api('GET', 'vault', token: $other)->assertStatus(401);
        $this->api('GET', 'vault', token: $account['token'])->assertStatus(401);
    }

    public function test_the_storages_are_unchanged_by_a_recovery(): void
    {
        $account = $this->createAccount();
        $before = $this->api('GET', 'vault', token: $account['token'])->json('items');

        $new = $this->api('PUT', 'account/password', $this->newPassword($this->recover($account)['grant']))->json('token');

        $this->assertSame($before, $this->api('GET', 'vault', token: $new)->json('items'));
    }

    public function test_wrong_words_send_no_mail_and_answer_as_an_unknown_address_does(): void
    {
        $account = $this->createAccount();
        Mail::fake();

        $wrong = $this->api('POST', 'auth/recover', ['email' => $account['email'], 'rec_auth' => $this->bytes()]);
        $unknown = $this->api('POST', 'auth/recover', ['email' => 'nobody@example.test', 'rec_auth' => $account['rec_auth']]);

        $wrong->assertStatus(403)->assertExactJson(['error' => 'invalid_credentials']);
        $this->assertSame($wrong->getContent(), $unknown->getContent());
        Mail::assertNothingSent();
    }

    public function test_the_words_of_a_storage_do_not_open_the_account(): void
    {
        $account = $this->createAccount();

        $this->api('POST', 'auth/recover', ['email' => $account['email'], 'rec_auth' => $account['auth_key']])->assertStatus(403);
    }

    public function test_nothing_is_released_before_the_code(): void
    {
        $account = $this->createAccount();

        $answer = $this->api('POST', 'auth/recover', ['email' => $account['email'], 'rec_auth' => $account['rec_auth']])->assertOk();

        $this->assertSame(['challenge'], array_keys($answer->json()));
    }

    public function test_a_recovery_code_does_not_sign_a_mac_in(): void
    {
        $account = $this->createAccount();
        $challenge = $this->api('POST', 'auth/recover', ['email' => $account['email'], 'rec_auth' => $account['rec_auth']])->json('challenge');

        $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $this->codeFor($account['email'])])->assertStatus(403);
    }

    public function test_a_grant_used_twice_is_refused_and_changes_nothing(): void
    {
        $account = $this->createAccount();
        $grant = $this->recover($account)['grant'];
        $first = $this->newPassword($grant);
        $this->api('PUT', 'account/password', $first)->assertOk();

        $this->api('PUT', 'account/password', $this->newPassword($grant))->assertStatus(403)->assertExactJson(['error' => 'invalid_grant']);
        $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $first['auth_key']])->assertOk();
    }

    public function test_a_grant_is_good_for_ten_minutes(): void
    {
        $account = $this->createAccount();
        $grant = $this->recover($account)['grant'];

        $this->travel(11)->minutes();

        $this->api('PUT', 'account/password', $this->newPassword($grant))->assertStatus(403)->assertExactJson(['error' => 'invalid_grant']);
        $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->assertOk();
    }

    public function test_a_grant_from_before_the_sessions_were_ended_is_refused(): void
    {
        $account = $this->createAccount();
        $grant = $this->recover($account)['grant'];

        $this->assertSame(0, $this->artisan('account:end-sessions', ['email' => $account['email']]));

        $this->api('PUT', 'account/password', $this->newPassword($grant))->assertStatus(403);
        $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->assertOk();
    }

    public function test_a_session_that_keeps_ending_the_others_cannot_stop_a_recovery_which_ends_it(): void
    {
        $account = $this->createAccount();
        $others = fn () => $this->api('POST', 'auth/logout-others', token: $account['token'])->assertOk();

        $challenge = $this->api('POST', 'auth/recover', ['email' => $account['email'], 'rec_auth' => $account['rec_auth']])->json('challenge');
        $others();
        $grant = $this->api('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $this->codeFor($account['email'])])->assertOk()->json('grant');
        $others();
        $this->api('PUT', 'account/password', $this->newPassword($grant))->assertOk();

        $this->api('GET', 'vault', token: $account['token'])->assertStatus(401);
    }

    public function test_a_reset_disconnects_google_and_setting_the_first_password_does_not(): void
    {
        $account = $this->createAccount('owner@gmail.com');
        $this->standInGoogle(['sub' => 'intruder-sub', 'email' => 'intruder@gmail.com']);
        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertOk();
        $this->api('PUT', 'account/password', $this->newPassword($this->recover($account)['grant']))->assertOk();
        $this->assertNull(Account::query()->whereKey($account['account_id'])->value('google_sub'));

        $google = $this->createGoogleAccount('other@gmail.com', 'other-sub');
        $this->api('PUT', 'account/password', $this->newPassword($this->recover($google)['grant']))->assertOk();
        $this->assertSame('other-sub', Account::query()->whereKey($google['account_id'])->value('google_sub'));
    }

    public function test_a_grant_from_before_a_password_change_is_refused_after_it(): void
    {
        $account = $this->createAccount();
        $grant = $this->recover($account)['grant'];
        $this->api('PUT', 'account/password', $this->newPassword('', $account['auth_key']), $account['token'])->assertOk();

        $this->api('PUT', 'account/password', $this->newPassword($grant))->assertStatus(403);
    }

    public function test_a_challenge_from_before_the_sessions_were_ended_is_refused_after_it(): void
    {
        $account = $this->createAccount();
        $challenge = $this->api('POST', 'auth/recover', ['email' => $account['email'], 'rec_auth' => $account['rec_auth']])->json('challenge');
        $code = $this->codeFor($account['email']);
        $this->assertSame(0, $this->artisan('account:end-sessions', ['email' => $account['email']]));

        $this->api('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $code])->assertStatus(403)->assertExactJson(['error' => 'invalid_code']);
    }

    public function test_no_recovery_key_no_account_but_the_password_still_works(): void
    {
        $account = $this->createAccount();

        $this->api('POST', 'auth/recover', ['email' => $account['email'], 'rec_auth' => $this->bytes()])->assertStatus(403);
        $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->assertOk();
    }

    public function test_a_grant_for_one_account_cannot_change_another_accounts_password(): void
    {
        $mine = $this->createAccount('mine@example.test');
        $yours = $this->createAccount('yours@example.test');
        $grant = $this->recover($mine)['grant'];
        $body = $this->newPassword($grant);

        $this->api('PUT', 'account/password', $body)->assertOk();

        $this->api('POST', 'auth/login', ['email' => 'yours@example.test', 'auth_key' => $yours['auth_key']])->assertOk();
        $this->api('POST', 'auth/login', ['email' => 'yours@example.test', 'auth_key' => $body['auth_key']])->assertStatus(403);
    }
}
