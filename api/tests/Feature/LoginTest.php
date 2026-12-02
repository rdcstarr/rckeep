<?php

namespace Tests\Feature;

use App\Mail\CodeMail;
use App\Models\Account;
use App\Models\Code;
use Illuminate\Support\Facades\Mail;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * Signing in on a new Mac: the password, then the mailed code.
 */
class LoginTest extends TestCase
{
    use TalksToTheApi;

    public function test_second_mac_signs_in_with_the_password_then_the_mailed_code_and_gets_the_slot(): void
    {
        $account = $this->createAccount();

        $challenge = $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $account['auth_key']])->assertOk()->json('challenge');
        $this->assertNotEmpty($challenge);

        $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $this->codeFor('owner@example.test'), 'name' => 'Second Mac'])
            ->assertOk()
            ->assertJson([
                'account_id' => $account['account_id'],
                'kdf' => $account['kdf'],
                'password_slot' => $account['password_slot'],
            ])
            ->assertJsonStructure(['token']);
    }

    public function test_the_new_session_opens_the_vault_and_the_old_one_stays_valid(): void
    {
        $account = $this->createAccount();
        $second = $this->signIn($account);

        $this->api('GET', 'vault', token: $second)->assertOk();
        $this->api('GET', 'vault', token: $account['token'])->assertOk();
    }

    public function test_a_mac_already_signed_in_is_never_asked_for_a_code(): void
    {
        $account = $this->createAccount();
        Mail::fake();

        $this->api('GET', 'vault', token: $account['token'])->assertOk();

        Mail::assertNothingSent();
    }

    public function test_wrong_password_sends_no_mail_and_answers_as_an_unknown_address_does(): void
    {
        $account = $this->createAccount();
        Mail::fake();

        $wrong = $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $this->bytes()]);
        $unknown = $this->api('POST', 'auth/login', ['email' => 'nobody@example.test', 'auth_key' => $account['auth_key']]);

        $wrong->assertStatus(403)->assertExactJson(['error' => 'invalid_credentials']);
        $this->assertSame($wrong->getContent(), $unknown->getContent());
        $this->assertSame($wrong->getStatusCode(), $unknown->getStatusCode());
        Mail::assertNothingSent();
    }

    public function test_an_account_without_a_password_refuses_a_password_sign_in_like_a_wrong_one(): void
    {
        $this->createGoogleAccount('google@example.test');
        Mail::fake();

        $this->api('POST', 'auth/login', ['email' => 'google@example.test', 'auth_key' => $this->bytes()])
            ->assertStatus(403)->assertExactJson(['error' => 'invalid_credentials']);
        Mail::assertNothingSent();
    }

    public function test_unknown_wrong_and_passwordless_cost_the_same_hashing_work(): void
    {
        $account = $this->createAccount();
        $this->createGoogleAccount('google@example.test');
        $key = $this->countHashing();
        $work = [];

        foreach ([
            'unknown' => ['nobody@example.test', $account['auth_key']],
            'wrong' => ['owner@example.test', $this->bytes()],
            'passwordless' => ['google@example.test', $account['auth_key']],
        ] as $case => [$email, $authKey]) {
            $key->verifierMacs = 0;
            $this->api('POST', 'auth/login', ['email' => $email, 'auth_key' => $authKey])->assertStatus(403);
            $work[$case] = $key->verifierMacs;
        }

        $this->assertSame(1, $work['unknown']);
        $this->assertCount(1, array_unique($work, SORT_REGULAR));
    }

    public function test_recovery_for_an_unknown_address_costs_the_same_hashing_work_as_a_wrong_key(): void
    {
        $account = $this->createAccount();
        $key = $this->countHashing();

        $this->api('POST', 'auth/recover', ['email' => 'nobody@example.test', 'rec_auth' => $account['rec_auth']])->assertStatus(403);
        $unknown = $key->verifierMacs;
        $key->verifierMacs = 0;
        $this->api('POST', 'auth/recover', ['email' => 'owner@example.test', 'rec_auth' => $this->bytes()])->assertStatus(403);

        $this->assertSame(1, $unknown);
        $this->assertSame($unknown, $key->verifierMacs);
    }

    public function test_nothing_of_the_account_is_released_before_the_code(): void
    {
        $account = $this->createAccount();
        $challenge = $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $account['auth_key']])->assertOk();

        $this->assertSame(['challenge'], array_keys($challenge->json()));
        $this->assertStringNotContainsString($account['password_slot'], $challenge->getContent());
    }

    public function test_a_wrong_code_gets_nothing_and_the_same_refusal_whatever_the_challenge(): void
    {
        $account = $this->createAccount();
        $challenge = $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $account['auth_key']])->json('challenge');
        $code = $this->codeFor('owner@example.test');
        $wrong = $code === '00000000' ? '11111111' : '00000000';

        $real = $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $wrong]);
        $made = $this->api('POST', 'auth/login/verify', ['challenge' => $this->bytes(), 'code' => $wrong]);

        $real->assertStatus(403)->assertExactJson(['error' => 'invalid_code']);
        $this->assertSame($real->getContent(), $made->getContent());
    }

    public function test_the_code_after_five_wrong_ones_is_refused_even_when_right(): void
    {
        $account = $this->createAccount();
        $challenge = $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $account['auth_key']])->json('challenge');
        $code = $this->codeFor('owner@example.test');
        $wrong = $code === '00000000' ? '11111111' : '00000000';

        foreach (range(1, 5) as $ignored) {
            $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $wrong])->assertStatus(403);
        }

        $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $code])->assertStatus(403)->assertExactJson(['error' => 'invalid_code']);
        $this->assertSame(5, Code::query()->where('purpose', 'login')->sole()->attempts);
    }

    public function test_a_sign_in_code_is_used_once_and_for_ten_minutes(): void
    {
        $account = $this->createAccount();
        $challenge = $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $account['auth_key']])->json('challenge');
        $code = $this->codeFor('owner@example.test');

        $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $code])->assertOk();
        $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $code])->assertStatus(403);

        $late = $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $account['auth_key']])->json('challenge');
        $lateCode = $this->codeFor('owner@example.test');
        $this->travel(11)->minutes();
        $this->api('POST', 'auth/login/verify', ['challenge' => $late, 'code' => $lateCode])->assertStatus(403);
    }

    public function test_a_challenge_does_not_take_the_code_of_another_challenge(): void
    {
        $account = $this->createAccount();
        $first = $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $account['auth_key']])->json('challenge');
        $firstCode = $this->codeFor('owner@example.test');
        $second = $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $account['auth_key']])->json('challenge');
        $secondCode = $this->codeFor('owner@example.test');

        $this->api('POST', 'auth/login/verify', ['challenge' => $second, 'code' => $firstCode])->assertStatus(403);
        $this->api('POST', 'auth/login/verify', ['challenge' => $first, 'code' => $firstCode])->assertOk();
        $this->api('POST', 'auth/login/verify', ['challenge' => $second, 'code' => $secondCode])->assertOk();
    }

    public function test_password_spraying_from_one_address_is_refused_with_the_time_to_wait_while_signed_in_macs_are_not_affected(): void
    {
        $account = $this->createAccount();

        foreach (range(1, config('rckeep.throttle.email_address.max')) as $ignored) {
            $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $this->bytes()])->assertStatus(403);
        }

        $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $this->bytes()])
            ->assertStatus(429)->assertHeader('Retry-After')->assertExactJson(['error' => 'too_many_attempts']);
        $this->api('GET', 'vault', token: $account['token'])->assertOk();
    }

    public function test_spraying_many_emails_from_one_address_is_refused_too(): void
    {
        foreach (range(1, config('rckeep.throttle.address.max')) as $i) {
            $this->api('POST', 'auth/login', ['email' => "n$i@example.test", 'auth_key' => $this->bytes()])->assertStatus(403);
        }

        $this->api('POST', 'auth/login', ['email' => 'x@example.test', 'auth_key' => $this->bytes()])->assertStatus(429);
    }

    public function test_the_throttle_lifts_when_its_window_has_passed(): void
    {
        foreach (range(1, config('rckeep.throttle.email_address.max') + 1) as $ignored) {
            $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $this->bytes()]);
        }

        $this->travel(11)->minutes();

        $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $this->bytes()])->assertStatus(403);
    }

    public function test_a_session_lives_for_as_long_as_it_is_used_and_ends_after_180_days_without(): void
    {
        $account = $this->createAccount();

        foreach (range(1, 3) as $ignored) {
            $this->travel(179)->days();
            $this->api('GET', 'vault', token: $account['token'])->assertOk();
        }

        $this->travel(181)->days();
        $this->api('GET', 'vault', token: $account['token'])->assertStatus(401)->assertExactJson(['error' => 'unauthenticated']);

        $unused = $this->signIn($account);
        $this->travel(179)->days();
        $this->api('GET', 'vault', token: $unused)->assertOk();

        $unused = $this->signIn($account);
        $this->travel(181)->days();
        $this->api('GET', 'vault', token: $unused)->assertStatus(401);
    }

    public function test_the_address_is_matched_whatever_its_case_and_a_code_goes_to_the_stored_one(): void
    {
        $account = $this->createAccount('owner@example.test');

        $this->api('POST', 'auth/login', ['email' => 'Owner@Example.Test', 'auth_key' => $account['auth_key']])->assertOk();

        Mail::assertSent(CodeMail::class, fn (CodeMail $m) => $m->hasTo('owner@example.test') && $m->purpose === 'login');
        $this->assertSame(1, Account::query()->count());
    }

    public function test_a_mac_that_sends_no_name_still_gets_its_session(): void
    {
        $account = $this->createAccount();

        foreach ([null, '', 'Mac'] as $name) {
            $challenge = $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $account['auth_key']])->json('challenge');

            $token = $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $this->codeFor('owner@example.test'), 'name' => $name])->assertOk()->json('token');

            $this->assertSame('Mac', $this->sessionName($token));
        }
    }

    public function test_the_session_carries_the_name_the_mac_gave_itself(): void
    {
        $account = $this->createAccount();

        $this->assertSame('Maria\'s MacBook', $this->sessionName($this->signIn($account, "Maria's MacBook")));
    }

    public function test_a_malformed_key_is_refused_before_anything_is_looked_up(): void
    {
        $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => 'short'])->assertStatus(422);
        $this->api('POST', 'auth/login', ['email' => 'owner@example.test'])->assertStatus(422);
    }
}
