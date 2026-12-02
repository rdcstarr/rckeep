<?php

namespace Tests\Feature;

use App\Models\Account;
use App\Models\Code;
use App\Models\Grant;
use App\Services\Revocations;
use Illuminate\Support\Facades\DB;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * Changing the password, with a session or a recovery grant, all of it or none.
 */
class PasswordTest extends TestCase
{
    use TalksToTheApi;

    /**
     * Builds a password-change request that proves the current key.
     *
     * @param  array<string, mixed>  $account  What `createAccount()` returned
     * @param  array<string, mixed>  $over  Members that replace the defaults
     * @return array<string, mixed> The body of `PUT account/password`
     */
    private function change(array $account, array $over = []): array
    {
        return $over + [
            'current_auth_key' => $account['auth_key'],
            'kdf' => ['m' => 262144, 't' => 3, 'p' => 4],
            'auth_key' => $this->bytes(),
            'password_slot' => $this->bytes(73),
            'name' => 'This Mac',
        ];
    }

    public function test_right_current_password_changes_it_keeps_this_mac_signed_in_and_signs_the_others_out(): void
    {
        $account = $this->createAccount();
        $other = $this->signIn($account);
        $body = $this->change($account);

        $new = $this->api('PUT', 'account/password', $body, $account['token'])->assertOk()->json('token');

        $this->api('GET', 'vault', token: $new)->assertOk();
        $this->api('GET', 'vault', token: $other)->assertStatus(401);
        $this->api('GET', 'vault', token: $account['token'])->assertStatus(401);
        $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $body['auth_key']])->assertOk();
        $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->assertStatus(403);
    }

    public function test_the_new_parameters_and_slot_are_served_after_the_change(): void
    {
        $account = $this->createAccount();
        $body = $this->change($account);

        $this->api('PUT', 'account/password', $body, $account['token'])->assertOk();

        $this->api('POST', 'auth/params', ['email' => $account['email']])->assertExactJson(['kdf' => $body['kdf']]);
        $token = $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $body['auth_key']])->json('challenge');
        $this->api('POST', 'auth/login/verify', ['challenge' => $token, 'code' => $this->codeFor($account['email'])])->assertJson(['password_slot' => $body['password_slot']]);
    }

    public function test_a_valid_session_with_a_wrong_current_password_is_refused_and_nothing_changes(): void
    {
        $account = $this->createAccount();
        $other = $this->signIn($account);

        $this->api('PUT', 'account/password', $this->change($account, ['current_auth_key' => $this->bytes()]), $account['token'])
            ->assertStatus(403)->assertExactJson(['error' => 'invalid_credentials']);

        $this->api('GET', 'vault', token: $other)->assertOk();
        $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->assertOk();
    }

    public function test_a_change_without_a_session_or_a_grant_is_refused(): void
    {
        $account = $this->createAccount();

        $this->api('PUT', 'account/password', $this->change($account))->assertStatus(401)->assertExactJson(['error' => 'unauthenticated']);
        $this->api('PUT', 'account/password', $this->change($account, ['current_auth_key' => null]), $account['token'])->assertStatus(422);
    }

    public function test_a_session_of_an_account_without_a_password_cannot_set_one_without_a_grant(): void
    {
        $google = $this->createGoogleAccount();
        $body = $this->change($google, ['current_auth_key' => $this->bytes()]);

        $this->api('PUT', 'account/password', $body, $google['token'])->assertStatus(403)->assertExactJson(['error' => 'invalid_credentials']);
        $this->assertNull(Account::query()->sole()->password_verifier);
    }

    public function test_the_change_ends_codes_challenges_and_grants_of_the_account_too(): void
    {
        $account = $this->createAccount();
        $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->assertOk();
        $this->api('POST', 'auth/recover', ['email' => $account['email'], 'rec_auth' => $account['rec_auth']])->assertOk();
        $this->assertGreaterThan(0, Code::query()->count());

        $this->api('PUT', 'account/password', $this->change($account), $account['token'])->assertOk();

        $this->assertSame(0, Code::query()->count());
        $this->assertSame(0, Grant::query()->where('account_id', $account['account_id'])->count());
    }

    public function test_a_password_change_whose_answer_is_dropped_leaves_the_new_password_and_ends_the_old_session(): void
    {
        $account = $this->createAccount();
        $body = $this->change($account);

        // The answer never reaches the Mac: all it can do is try the old session, then sign in with the new password.
        $this->api('PUT', 'account/password', $body, $account['token'])->assertOk();

        $this->api('GET', 'vault', token: $account['token'])->assertStatus(401);
        $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $body['auth_key']])->assertOk();
    }

    public function test_everything_the_change_touches_changes_together_or_not_at_all(): void
    {
        $account = $this->createAccount();
        $other = $this->signIn($account);
        $before = (array) DB::table('accounts')->first();
        // Ending the sessions is the last step of the change; when it fails the new password must not stand.
        $this->app->bind(Revocations::class, fn () => new class extends Revocations
        {
            /**
             * Ends the sessions as the real one does, then fails, to show that nothing before it stands.
             *
             * @param  Account  $account  The account
             * @param  int|null  $exceptToken  The session that stays
             */
            public function endAll(Account $account, ?int $exceptToken = null): void
            {
                parent::endAll($account, $exceptToken);

                throw new \RuntimeException('database went away');
            }
        });

        $this->api('PUT', 'account/password', $this->change($account), $account['token'])->assertStatus(500);

        $this->assertSame($before, (array) DB::table('accounts')->first());
        $this->api('GET', 'vault', token: $other)->assertOk();
        $this->api('GET', 'vault', token: $account['token'])->assertOk();
    }

    public function test_a_session_ended_by_another_change_cannot_change_the_password(): void
    {
        $account = $this->createAccount();
        $second = $this->signIn($account);
        $this->api('PUT', 'account/password', $this->change($account), $second)->assertOk();

        $this->api('PUT', 'account/password', $this->change($account), $account['token'])->assertStatus(401);
    }

    public function test_weak_parameters_are_refused(): void
    {
        $account = $this->createAccount();
        $body = $this->change($account);
        $body['kdf']['t'] = 1;

        $this->api('PUT', 'account/password', $body, $account['token'])->assertStatus(422);
    }

    public function test_guessing_the_current_password_with_a_session_is_throttled(): void
    {
        $account = $this->createAccount();

        foreach (range(1, config('rckeep.throttle.account_password.max')) as $ignored) {
            $this->api('PUT', 'account/password', $this->change($account, ['current_auth_key' => $this->bytes()]), $account['token'])->assertStatus(403);
        }

        $this->api('PUT', 'account/password', $this->change($account), $account['token'])->assertStatus(429)->assertHeader('Retry-After');
    }

    public function test_the_session_a_password_change_leaves_carries_the_name_the_mac_gave_and_mac_when_it_gave_none(): void
    {
        $account = $this->createAccount();

        $first = $this->change($account, ['name' => 'Renamed Mac']);
        $named = $this->api('PUT', 'account/password', $first, $account['token'])->assertOk()->json('token');
        $this->assertSame('Renamed Mac', $this->sessionName($named));

        $body = $this->change(['auth_key' => $first['auth_key']]);
        unset($body['name']);
        $unnamed = $this->api('PUT', 'account/password', $body, $named)->assertOk()->json('token');
        $this->assertSame('Mac', $this->sessionName($unnamed));
    }

    public function test_a_password_change_disconnects_google(): void
    {
        $account = $this->createAccount('owner@gmail.com');
        $this->standInGoogle();
        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertOk();

        $this->api('PUT', 'account/password', ['current_auth_key' => $account['auth_key'], 'kdf' => $account['kdf'], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)], $account['token'])->assertOk();

        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403)->assertExactJson(['error' => 'address_has_account']);
    }
}
