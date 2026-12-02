<?php

namespace Tests\Feature;

use App\Mail\CodeMail;
use App\Models\Account;
use App\Models\GoogleChallenge;
use App\Services\Codes;
use App\Services\Throttle;
use App\Support\ServerKey;
use Illuminate\Contracts\Http\Kernel;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Mail;
use Illuminate\Support\Str;
use Illuminate\Testing\TestResponse;
use PHPUnit\Framework\Attributes\DataProvider;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * Guessing is slowed rather than anybody locked out: every limit lets exactly its maximum through, counts atomically,
 * and spares whoever holds a valid challenge or session.
 */
class ThrottleTest extends TestCase
{
    use TalksToTheApi;

    /**
     * Lists every endpoint that limits an address.
     *
     * @return array<string, array{0: string, 1: string, 2: string}> The method, the path and the kind of body each takes
     */
    public static function addressLimited(): array
    {
        return [
            'params' => ['POST', 'auth/params', 'email'],
            'register start' => ['POST', 'auth/register/start', 'email'],
            'register verify' => ['POST', 'auth/register/verify', 'handle'],
            'register' => ['POST', 'auth/register', 'register'],
            'login' => ['POST', 'auth/login', 'login'],
            'login verify' => ['POST', 'auth/login/verify', 'challenge'],
            'recover' => ['POST', 'auth/recover', 'recover'],
            'recover verify' => ['POST', 'auth/recover/verify', 'challenge'],
            'google' => ['POST', 'auth/google', 'google'],
            'password with a grant' => ['PUT', 'account/password', 'grant'],
        ];
    }

    /**
     * Makes a well-formed body for an endpoint, one that asks for something different every time.
     *
     * @param  string  $kind  The kind of body, as `addressLimited` names it
     * @return array<string, mixed> The body
     */
    private function body(string $kind): array
    {
        return match ($kind) {
            'email' => ['email' => 'n'.Str::random(8).'@example.test'],
            'handle' => ['handle' => $this->bytes(), 'code' => '12345678'],
            'register' => $this->registrationBody($this->secrets('x@example.test'), $this->bytes()),
            'login' => ['email' => 'n'.Str::random(8).'@example.test', 'auth_key' => $this->bytes()],
            'recover' => ['email' => 'n'.Str::random(8).'@example.test', 'rec_auth' => $this->bytes()],
            'challenge' => ['challenge' => $this->bytes(), 'code' => '12345678'],
            'google' => $this->googleBody(),
            'grant' => ['grant' => $this->bytes(), 'kdf' => ['m' => 262144, 't' => 3, 'p' => 4], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)],
        };
    }

    #[DataProvider('addressLimited')]
    public function test_each_endpoint_lets_one_address_through_exactly_the_maximum_and_refuses_the_next_with_the_time_to_wait(string $method, string $path, string $kind): void
    {
        config(['rckeep.throttle.address.max' => 3, 'rckeep.throttle.failed.max' => 3, 'rckeep.registration.open' => false]);
        $this->standInGoogle(status: 400);

        foreach (range(1, 3) as $ignored) {
            $this->assertNotSame(429, $this->api($method, $path, $this->body($kind))->getStatusCode());
        }

        $this->api($method, $path, $this->body($kind))->assertStatus(429)->assertExactJson(['error' => 'too_many_attempts'])->assertHeader('Retry-After');
    }

    public function test_one_email_from_one_address_is_limited_more_strictly_than_the_address_alone_and_another_address_is_not_affected(): void
    {
        config(['rckeep.throttle.email_address.max' => 2]);
        $body = ['email' => 'owner@example.test', 'auth_key' => $this->bytes()];

        $this->api('POST', 'auth/login', $body)->assertStatus(403);
        $this->api('POST', 'auth/login', $body)->assertStatus(403);
        $this->api('POST', 'auth/login', $body)->assertStatus(429)->assertHeader('Retry-After');

        $this->withServerVariables(['REMOTE_ADDR' => '203.0.113.9']);
        $this->api('POST', 'auth/login', $body)->assertStatus(403);
    }

    public function test_one_email_has_a_ceiling_across_addresses_past_which_each_network_keeps_a_few_attempts_until_a_ceiling_nobody_passes(): void
    {
        config(['rckeep.throttle.email' => ['max' => 3, 'reserved' => 1, 'most' => 5, 'seconds' => 600]]);
        $wrong = function (string $address, string $email = 'owner@example.test') {
            $this->withServerVariables(['REMOTE_ADDR' => $address]);

            return $this->api('POST', 'auth/login', ['email' => $email, 'auth_key' => $this->bytes()]);
        };

        foreach (['203.0.113.1', '203.0.113.2', '203.0.113.2', '203.0.113.3'] as $address) {
            $wrong($address)->assertStatus(403);
        }

        // What is refused is not counted, or one network could use up what is kept for the others.
        foreach (range(1, 4) as $ignored) {
            $wrong('203.0.113.3')->assertStatus(429);
        }
        $wrong('203.0.113.4')->assertStatus(403);
        $wrong('203.0.113.5')->assertStatus(429);
        $wrong('203.0.113.6', 'other@example.test')->assertStatus(403);
    }

    /**
     * @return array<string, array{0: string, 1: string}> The endpoints that check a secret somebody may guess at, and the member it is sent in
     */
    public static function guessable(): array
    {
        return ['login' => ['auth/login', 'auth_key'], 'recover' => ['auth/recover', 'rec_auth']];
    }

    #[DataProvider('guessable')]
    public function test_strangers_on_many_networks_cannot_lock_an_owner_out(string $path, string $secret): void
    {
        $account = $this->createAccount();

        foreach (range(1, 10) as $network) {
            $this->withServerVariables(['REMOTE_ADDR' => "2001:db8:0:{$network}00::1"]);

            foreach (range(1, 10) as $ignored) {
                $this->api('POST', $path, ['email' => $account['email'], $secret => $this->bytes()])->assertStatus(403);
            }
        }

        $this->withServerVariables(['REMOTE_ADDR' => '203.0.113.9']);
        $this->api('POST', $path, ['email' => $account['email'], $secret => $this->bytes()])->assertStatus(403);
        $this->api('POST', $path, ['email' => $account['email'], $secret => $this->bytes()])->assertStatus(403);
        $this->api('POST', $path, ['email' => $account['email'], $secret => $account[$secret]])->assertOk();
    }

    #[DataProvider('guessable')]
    public function test_the_attempts_at_one_email_stay_bounded_and_the_right_secret_meets_the_same_limits_as_a_wrong_one(string $path, string $secret): void
    {
        $account = $this->createAccount();
        config(['rckeep.throttle.email' => ['max' => 2, 'reserved' => 1, 'most' => 4, 'seconds' => 600]]);

        // A right secret that passed where a wrong one is refused would answer every guess past the limit.
        foreach (range(1, 4) as $network) {
            $this->withServerVariables(['REMOTE_ADDR' => "203.0.113.$network"]);
            $this->api('POST', $path, ['email' => $account['email'], $secret => $this->bytes()])->assertStatus(403);
        }

        $this->withServerVariables(['REMOTE_ADDR' => '203.0.113.9']);
        $this->api('POST', $path, ['email' => $account['email'], $secret => $account[$secret]])->assertStatus(429);

        config(['rckeep.throttle.email.most' => 1000]);
        $this->withServerVariables(['REMOTE_ADDR' => '203.0.113.1']);
        $this->api('POST', $path, ['email' => $account['email'], $secret => $account[$secret]])->assertStatus(429);
    }

    public function test_the_time_to_wait_past_the_ceiling_tells_nothing_about_when_others_tried(): void
    {
        $this->freezeTime();
        config(['rckeep.throttle.email' => ['max' => 1, 'reserved' => 1, 'most' => 1000, 'seconds' => 600]]);
        $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $this->bytes()])->assertStatus(403);

        $this->travel(200)->seconds();
        $this->withServerVariables(['REMOTE_ADDR' => '203.0.113.9']);
        $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $this->bytes()])->assertStatus(403);
        $this->travel(50)->seconds();

        // Of the two windows this one opened 50 seconds ago, the other 250.
        $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $this->bytes()])->assertStatus(429)->assertHeader('Retry-After', '550');
    }

    public function test_many_slash_64_blocks_of_one_slash_56_and_of_one_slash_48_share_wider_limits(): void
    {
        config(['rckeep.throttle.address.max' => 1]);
        $ask = function (string $address, int $n) {
            $this->withServerVariables(['REMOTE_ADDR' => $address]);

            return $this->api('POST', 'auth/params', ['email' => "n$n@example.test"])->getStatusCode();
        };

        $sameBlock = array_map(fn (int $i) => $ask(sprintf('2001:db8:1:1%02x::1', $i), $i), range(1, 6));
        $this->assertSame([200, 200, 200, 200, 429, 429], $sameBlock);

        // Other /56 blocks of the same /48: sixteen in all, four of which are spent.
        $sameSite = array_map(fn (int $i) => $ask(sprintf('2001:db8:1:%02x00::1', $i + 16), 100 + $i), range(1, 13));
        $this->assertSame([...array_fill(0, 12, 200), 429], $sameSite);

        $this->assertSame(200, $ask('2001:db8:2:100::1', 200));
    }

    public function test_the_attempts_kept_past_the_ceiling_are_a_slash_48s_and_not_each_slash_64s(): void
    {
        config(['rckeep.throttle.email' => ['max' => 0, 'reserved' => 2, 'most' => 1000, 'seconds' => 600]]);
        $statuses = array_map(function (int $i) {
            $this->withServerVariables(['REMOTE_ADDR' => "2001:db8:1:{$i}00::1"]);

            return $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $this->bytes()])->getStatusCode();
        }, range(1, 4));

        $this->assertSame([403, 403, 429, 429], $statuses);
    }

    public function test_the_ceiling_is_a_hundred_and_the_strict_limit_ten_by_default(): void
    {
        $this->assertSame(['max' => 100, 'reserved' => 3, 'most' => 1000, 'seconds' => 600], config('rckeep.throttle.email'));
        $this->assertSame(10, config('rckeep.throttle.email_address.max'));
        $this->assertSame(['own' => 5, 'shared' => 5, 'reserved' => 2, 'most' => 20, 'network' => 20, 'total' => 500], config('rckeep.mails'));
    }

    public function test_an_ipv6_address_is_counted_by_its_slash_64(): void
    {
        config(['rckeep.throttle.address.max' => 2]);

        $this->withServerVariables(['REMOTE_ADDR' => '2001:db8:1:2::1']);
        $this->api('POST', 'auth/params', ['email' => 'a@example.test'])->assertOk();
        $this->withServerVariables(['REMOTE_ADDR' => '2001:db8:1:2:ffff:ffff:ffff:ffff']);
        $this->api('POST', 'auth/params', ['email' => 'b@example.test'])->assertOk();
        $this->withServerVariables(['REMOTE_ADDR' => '2001:db8:1:2:1234::5']);
        $this->api('POST', 'auth/params', ['email' => 'c@example.test'])->assertStatus(429);

        $this->withServerVariables(['REMOTE_ADDR' => '2001:db8:1:3::1']);
        $this->api('POST', 'auth/params', ['email' => 'd@example.test'])->assertOk();
    }

    public function test_throttle_keys_are_keyed_hashes_that_name_neither_the_address_nor_the_email(): void
    {
        $this->withServerVariables(['REMOTE_ADDR' => '203.0.113.77']);
        $this->api('POST', 'auth/params', ['email' => 'visible@example.test'])->assertOk();
        $this->api('POST', 'auth/login', ['email' => 'visible@example.test', 'auth_key' => $this->bytes()])->assertStatus(403);
        $this->api('POST', 'auth/register/start', ['email' => 'visible@example.test'])->assertOk();

        $rows = DB::table('cache')->pluck('key')->all();

        $this->assertNotEmpty($rows);
        foreach ($rows as $key) {
            $this->assertStringNotContainsString('visible', $key);
            $this->assertStringNotContainsString('203.0.113', $key);
            $this->assertStringNotContainsString('example', $key);
            $this->assertMatchesRegularExpression('/^rckeep-cache-[A-Za-z0-9_.:-]+$/', $key);
        }
    }

    public function test_a_signed_in_mac_is_never_refused_because_of_what_others_did_from_its_address(): void
    {
        $account = $this->createAccount();
        config(['rckeep.throttle.address.max' => 1, 'rckeep.throttle.failed.max' => 1]);
        $this->api('PUT', 'account/password', $this->body('grant'));
        $this->api('PUT', 'account/password', $this->body('grant'))->assertStatus(429);

        $this->api('GET', 'vault', token: $account['token'])->assertOk();
        $change = ['current_auth_key' => $account['auth_key'], 'kdf' => $account['kdf'], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)];
        $this->api('PUT', 'account/password', $change, $account['token'])->assertOk();
    }

    public function test_a_valid_challenge_and_secret_is_never_refused_because_of_others_failures_from_the_same_address(): void
    {
        $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $this->standInGoogle();
        $challenge = $this->api('POST', 'auth/google', $this->googleBody())->json();
        $words = $this->sixWords();
        config(['rckeep.throttle.failed.max' => 3]);

        foreach (range(1, 3) as $ignored) {
            $this->api('POST', 'auth/google/result', ['challenge' => (string) Str::uuid(), 'secret' => $this->bytes(), 'appr_auth' => $words['appr_auth']])->assertStatus(403);
        }
        $this->api('POST', 'auth/google/result', ['challenge' => (string) Str::uuid(), 'secret' => $this->bytes(), 'appr_auth' => $words['appr_auth']])->assertStatus(429);

        foreach (range(1, 25) as $ignored) {
            $this->api('POST', 'auth/google/result', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'appr_auth' => $words['appr_auth']])
                ->assertOk()->assertJsonPath('state', 'waiting');
        }
        $this->api('POST', 'auth/google/recover', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'rec_auth' => $this->bytes()])->assertStatus(403)->assertJson(['error' => 'invalid_credentials']);
    }

    public function test_guessing_the_current_password_of_an_account_is_limited_per_account_and_not_per_address(): void
    {
        $mine = $this->createAccount('mine@example.test');
        $yours = $this->createAccount('yours@example.test');
        config(['rckeep.throttle.account_password.max' => 3]);
        $wrong = fn (array $account) => $this->api('PUT', 'account/password', ['current_auth_key' => $this->bytes(), 'kdf' => $account['kdf'], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)], $account['token']);

        foreach (range(1, 3) as $ignored) {
            $wrong($mine)->assertStatus(403);
        }
        $wrong($mine)->assertStatus(429)->assertHeader('Retry-After');
        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $this->bytes()]), $mine['token'])->assertStatus(429);
        $this->api('DELETE', 'account/google', ['current_auth_key' => $this->bytes()], $mine['token'])->assertStatus(429);

        $wrong($yours)->assertStatus(403);
    }

    /**
     * Asks for a sign-in or recovery code from an address, with the right secret.
     *
     * @param  array<string, mixed>  $account  What `createAccount()` returned
     * @param  string  $purpose  login or recover
     * @param  string  $address  Where the request comes from
     * @return TestResponse<JsonResponse> The response
     */
    private function askCode(array $account, string $purpose, string $address): TestResponse
    {
        $this->withServerVariables(['REMOTE_ADDR' => $address]);

        return $this->api('POST', "auth/$purpose", ['email' => $account['email']] + ($purpose === 'login' ? ['auth_key' => $account['auth_key']] : ['rec_auth' => $account['rec_auth']]));
    }

    /**
     * @return array<string, array{0: string}> The purposes whose codes follow a proof
     */
    public static function provenPurposes(): array
    {
        return ['login' => ['login'], 'recover' => ['recover']];
    }

    #[DataProvider('provenPurposes')]
    public function test_whoever_holds_the_password_or_the_words_cannot_use_up_the_owners_codes(string $purpose): void
    {
        $account = $this->createAccount();
        config(['rckeep.throttle.email_address.max' => 50]);

        // From somewhere else: the mails of the hour, and wrong codes for every one of them.
        foreach (range(1, 5) as $ignored) {
            $challenge = $this->askCode($account, $purpose, '203.0.113.1')->assertOk()->json('challenge');
            $right = $this->codeFor($account['email']);

            foreach (range(1, 5) as $ignoredToo) {
                $this->api('POST', "auth/$purpose/verify", ['challenge' => $challenge, 'code' => $right === '00000000' ? '11111111' : '00000000'])->assertStatus(403);
            }
        }
        $this->askCode($account, $purpose, '203.0.113.1')->assertStatus(429)->assertHeader('Retry-After');

        $challenge = $this->askCode($account, $purpose, '203.0.113.2')->assertOk()->json('challenge');
        $this->api('POST', "auth/$purpose/verify", ['challenge' => $challenge, 'code' => $this->codeFor($account['email'])])->assertOk();
    }

    #[DataProvider('provenPurposes')]
    public function test_the_codes_mailed_to_one_address_stay_bounded_wherever_they_are_asked_from(string $purpose): void
    {
        $account = $this->createAccount();
        config(['rckeep.throttle.email_address.max' => 50]);
        Mail::fake();

        foreach (range(1, 14) as $network) {
            foreach (range(1, 5) as $ignored) {
                $this->askCode($account, $purpose, "203.0.113.$network");
            }
        }

        // Five from the first, two from each of the next, and no more than twenty: a hundred guesses at all of them.
        Mail::assertSent(CodeMail::class, 20);
    }

    public function test_replacing_the_password_starts_the_count_of_mails_again(): void
    {
        $account = $this->createAccount();
        config(['rckeep.throttle.email_address.max' => 50]);
        foreach (range(1, 5) as $ignored) {
            $this->askCode($account, 'login', '127.0.0.1')->assertOk();
        }
        $this->askCode($account, 'login', '127.0.0.1')->assertStatus(429);

        $new = ['kdf' => $account['kdf'], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)];
        $this->api('PUT', 'account/password', ['current_auth_key' => $account['auth_key']] + $new, $account['token'])->assertOk();

        $this->askCode(['auth_key' => $new['auth_key']] + $account, 'login', '127.0.0.1')->assertOk();
    }

    public function test_what_a_neighbour_at_the_same_address_failed_at_refuses_no_live_code_and_no_grant(): void
    {
        $account = $this->createAccount();
        config(['rckeep.throttle.failed.max' => 1]);
        $spend = function (string $method, string $path, string $kind): void {
            $this->api($method, $path, $this->body($kind))->assertStatus(403);
            $this->api($method, $path, $this->body($kind))->assertStatus(429);
        };

        $login = $this->askCode($account, 'login', '127.0.0.1')->json('challenge');
        $code = $this->codeFor($account['email']);
        $spend('POST', 'auth/login/verify', 'challenge');
        // A wrong code for a live challenge costs a try of the challenge and nothing of the address.
        $this->api('POST', 'auth/login/verify', ['challenge' => $login, 'code' => $code === '00000000' ? '11111111' : '00000000'])->assertStatus(403);
        $this->api('POST', 'auth/login/verify', ['challenge' => $login, 'code' => $code])->assertOk();

        $recover = $this->askCode($account, 'recover', '127.0.0.1')->json('challenge');
        $spend('POST', 'auth/recover/verify', 'challenge');
        $grant = $this->api('POST', 'auth/recover/verify', ['challenge' => $recover, 'code' => $this->codeFor($account['email'])])->assertOk()->json('grant');
        $spend('PUT', 'account/password', 'grant');
        $this->api('PUT', 'account/password', ['grant' => $grant] + $this->body('grant'))->assertOk();

        $handle = $this->startRegistration('new@example.test');
        $spend('POST', 'auth/register/verify', 'handle');
        $grant = $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $this->codeFor('new@example.test')])->assertOk()->json('grant');
        $spend('POST', 'auth/register', 'register');
        $this->api('POST', 'auth/register', $this->registrationBody($this->secrets('new@example.test'), $grant))->assertCreated();
    }

    public function test_a_code_that_spent_its_tries_proves_nothing_any_more(): void
    {
        $account = $this->createAccount();
        config(['rckeep.throttle.failed.max' => 1]);
        $login = $this->askCode($account, 'login', '127.0.0.1')->json('challenge');
        $code = $this->codeFor($account['email']);
        $guess = fn (string $code) => $this->api('POST', 'auth/login/verify', ['challenge' => $login, 'code' => $code]);

        foreach (range(1, 6) as $ignored) {
            $guess($code === '00000000' ? '11111111' : '00000000')->assertStatus(403);
        }

        $guess($code)->assertStatus(429);
    }

    public function test_a_stranger_cannot_keep_an_address_from_registering_and_learns_nothing_from_what_others_asked(): void
    {
        config(['rckeep.throttle.email_address.max' => 50]);
        $ask = function (string $address) {
            $this->withServerVariables(['REMOTE_ADDR' => $address]);

            return $this->api('POST', 'auth/register/start', ['email' => 'owner@example.test']);
        };
        foreach (range(1, 5) as $ignored) {
            $ask('203.0.113.1')->assertOk();
        }
        $ask('203.0.113.1')->assertStatus(429);

        foreach (range(1, 2) as $ignored) {
            $handle = $ask('203.0.113.2')->assertOk()->json('handle');
        }
        $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $this->codeFor('owner@example.test')])->assertOk();

        // Past what is kept for it the answer is the usual one and no mail follows: a refusal here would tell that others asked.
        Mail::fake();
        $ask('203.0.113.2')->assertOk();
        $ask('203.0.113.2')->assertOk();
        $ask('203.0.113.2')->assertOk();
        Mail::assertNothingSent();
        $ask('203.0.113.2')->assertStatus(429);
    }

    public function test_a_handle_whose_code_was_not_mailed_does_not_take_the_digits_that_were_drawn(): void
    {
        $this->app->bind(Codes::class, fn ($app) => new class($app->make(ServerKey::class), $app->make(Throttle::class)) extends Codes
        {
            /**
             * Draws the one code this test knows.
             *
             * @return string Eight digits
             */
            protected function digits(): string
            {
                return '04821377';
            }
        });
        $give = fn (string $handle) => $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => '04821377']);

        // Mailed, they are the code.
        $give($this->startRegistration('mailed@example.test'))->assertOk();

        config(['rckeep.mails.total' => 0]);
        Mail::fake();
        $handle = $this->startRegistration('owner@example.test');
        Mail::assertNothingSent();
        $give($handle)->assertStatus(403);
    }

    public function test_the_registration_mails_of_the_hour_are_bounded_for_a_network_and_for_everybody_and_leave_the_others_theirs(): void
    {
        $account = $this->createAccount();
        config(['rckeep.throttle.address.max' => 50, 'rckeep.mails.network' => 4, 'rckeep.mails.total' => 6]);
        Mail::fake();
        $ask = function (string $address, int $n) {
            $this->withServerVariables(['REMOTE_ADDR' => $address]);

            return $this->api('POST', 'auth/register/start', ['email' => "n$n@example.test"])->getStatusCode();
        };

        // Creating the account was this hour's first registration mail, so five are left.
        $this->assertSame([200, 200, 200, 200, 429], array_map(fn (int $n) => $ask('203.0.113.1', $n), range(1, 5)));
        Mail::assertSent(CodeMail::class, 4);
        $this->assertSame([200, 200, 200], array_map(fn (int $n) => $ask('203.0.113.2', $n), range(11, 13)));
        Mail::assertSent(CodeMail::class, 5);

        $this->askCode($account, 'login', '203.0.113.3')->assertOk();
        $this->askCode($account, 'recover', '203.0.113.3')->assertOk();
        Mail::assertSent(CodeMail::class, 7);
    }

    public function test_addresses_that_cannot_register_take_nothing_from_the_mails_of_the_hour(): void
    {
        config(['rckeep.registration.open' => false, 'rckeep.registration.emails' => ['listed@example.test'], 'rckeep.mails.total' => 1]);
        Mail::fake();

        foreach (range(1, 3) as $n) {
            $this->startRegistration("stranger$n@example.test");
        }
        $this->startRegistration('listed@example.test');

        Mail::assertSent(CodeMail::class, 1);
    }

    public function test_the_mails_left_for_everybody_do_not_show_whether_an_address_has_an_account(): void
    {
        $this->createGoogleAccount('taken@example.test');
        Mail::fake();

        foreach (['taken@example.test', 'free@example.test'] as $index => $probed) {
            $this->travel(2 * $index)->hours();
            config(['rckeep.mails.total' => 2]);
            $this->startRegistration("stranger$index@example.test");
            $this->startRegistration($probed);
            $this->startRegistration("stranger-too$index@example.test");

            // The last mail of the hour is spent on the probed address, whether or not one left for it.
            Mail::assertSent(CodeMail::class, fn (CodeMail $m) => $m->hasTo("stranger$index@example.test"));
            Mail::assertNotSent(CodeMail::class, fn (CodeMail $m) => $m->hasTo("stranger-too$index@example.test"));
        }
    }

    public function test_the_variants_of_one_mailbox_share_its_registration_mails(): void
    {
        config(['rckeep.throttle.email_address.max' => 50]);

        foreach (['victim@gmail.com', 'v.ictim@gmail.com', 'victim+1@gmail.com', 'victim+2@googlemail.com', 'VICTIM@gmail.com'] as $email) {
            $this->startRegistration($email);
        }

        $this->api('POST', 'auth/register/start', ['email' => 'vic.tim+3@gmail.com'])->assertStatus(429);
        $this->startRegistration('another@gmail.com');
    }

    public function test_a_session_ends_the_others_only_a_few_times_in_a_window_and_another_session_is_not_affected(): void
    {
        $account = $this->createAccount();
        foreach (range(1, 5) as $ignored) {
            $this->api('POST', 'auth/logout-others', token: $account['token'])->assertOk();
        }
        $this->api('POST', 'auth/logout-others', token: $account['token'])->assertStatus(429)->assertHeader('Retry-After');

        $second = $this->signIn($account);
        $this->api('POST', 'auth/logout-others', token: $second)->assertOk();
        $this->api('GET', 'vault', token: $account['token'])->assertStatus(401);
    }

    public function test_expired_cache_rows_are_deleted_where_expired_codes_are(): void
    {
        DB::table('cache')->insert([
            ['key' => 'rckeep-cache-old', 'value' => 's:1:"1";', 'expiration' => time() - 100],
            ['key' => 'rckeep-cache-live', 'value' => 's:1:"1";', 'expiration' => time() + 1000],
        ]);

        $this->startRegistration('owner@example.test');

        $keys = DB::table('cache')->pluck('key')->all();
        $this->assertNotContains('rckeep-cache-old', $keys);
        $this->assertContains('rckeep-cache-live', $keys);
    }

    public function test_deleting_an_account_deletes_its_throttle_rows_and_only_its_own(): void
    {
        $this->createAccount('gone@example.test');
        $other = $this->createAccount('stays@example.test');
        config(['rckeep.throttle.email_address.max' => 2]);
        $this->api('POST', 'auth/login', ['email' => 'gone@example.test', 'auth_key' => $this->bytes()])->assertStatus(403);
        $this->api('POST', 'auth/login', ['email' => 'gone@example.test', 'auth_key' => $this->bytes()])->assertStatus(403);
        $this->api('POST', 'auth/login', ['email' => 'stays@example.test', 'auth_key' => $this->bytes()])->assertStatus(403);
        $this->api('POST', 'auth/login', ['email' => 'stays@example.test', 'auth_key' => $this->bytes()])->assertStatus(403);
        $before = DB::table('cache')->count();

        $this->assertSame(0, $this->artisan('account:delete', ['email' => 'gone@example.test', '--force' => true]));

        $this->assertLessThan($before, DB::table('cache')->count());
        // The counters of the deleted address start again; the other's do not.
        $this->api('POST', 'auth/login', ['email' => 'gone@example.test', 'auth_key' => $this->bytes()])->assertStatus(403);
        $this->api('POST', 'auth/login', ['email' => 'stays@example.test', 'auth_key' => $this->bytes()])->assertStatus(429);
        $this->assertNotNull(Account::query()->where('email', $other['email'])->first());
    }

    public function test_the_mail_limit_lets_five_through_per_address_and_purpose_and_refuses_the_sixth(): void
    {
        $account = $this->createAccount();
        config(['rckeep.throttle.email_address.max' => 50]);

        foreach (range(1, 5) as $ignored) {
            $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $account['auth_key']])->assertOk();
        }

        $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $account['auth_key']])->assertStatus(429)->assertHeader('Retry-After');
        $this->assertSame(5, (int) config('rckeep.mails.own'));
    }

    public function test_the_recovery_mail_limit_lets_five_through_and_refuses_the_sixth_without_touching_sign_in(): void
    {
        $account = $this->createAccount();
        config(['rckeep.throttle.email_address.max' => 50]);

        foreach (range(1, 5) as $ignored) {
            $this->api('POST', 'auth/recover', ['email' => 'owner@example.test', 'rec_auth' => $account['rec_auth']])->assertOk();
        }

        $this->api('POST', 'auth/recover', ['email' => 'owner@example.test', 'rec_auth' => $account['rec_auth']])->assertStatus(429)->assertHeader('Retry-After');
        $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $account['auth_key']])->assertOk();
    }

    public function test_registration_and_the_google_pending_path_share_one_mail_limit_per_address(): void
    {
        config(['rckeep.throttle.email_address.max' => 50]);
        $this->standInGoogle(['email' => 'me@own-domain.example']);

        foreach (range(1, 3) as $ignored) {
            $this->startRegistration('me@own-domain.example');
        }
        foreach (range(1, 2) as $ignored) {
            $this->api('POST', 'auth/google', $this->googleBody())->assertOk()->assertJsonPath('status', 'pending');
        }

        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(429)->assertHeader('Retry-After');
        $this->api('POST', 'auth/register/start', ['email' => 'me@own-domain.example'])->assertStatus(429);
    }

    public function test_the_tries_a_challenge_allows_are_five_and_the_codes_a_vault_holds_are_bounded(): void
    {
        $this->assertSame(5, config('rckeep.approval.tries'));
        $this->assertSame(5, config('rckeep.code.tries'));
        $this->assertSame(200, config('rckeep.max_items'));
        $this->assertSame(0, GoogleChallenge::query()->count());
    }

    public function test_an_ipv4_address_written_as_an_ipv6_one_counts_as_the_ipv4_address_and_not_as_a_slash_64(): void
    {
        config(['rckeep.throttle.address.max' => 2]);

        foreach (['203.0.113.5', '::ffff:203.0.113.5'] as $address) {
            $this->withServerVariables(['REMOTE_ADDR' => $address]);
            $this->api('POST', 'auth/params', ['email' => 'a@example.test'])->assertOk();
        }
        $this->withServerVariables(['REMOTE_ADDR' => '::ffff:203.0.113.5']);
        $this->api('POST', 'auth/params', ['email' => 'b@example.test'])->assertStatus(429);

        // Another IPv4 address is another client, though both sit in one ::ffff:0:0/96 block and one /64.
        $this->withServerVariables(['REMOTE_ADDR' => '::ffff:203.0.113.6']);
        $this->api('POST', 'auth/params', ['email' => 'c@example.test'])->assertOk();
        $this->withServerVariables(['REMOTE_ADDR' => '203.0.113.6']);
        $this->api('POST', 'auth/params', ['email' => 'd@example.test'])->assertOk();
    }

    public function test_the_counters_are_keyed_hashes_computed_with_the_server_key(): void
    {
        $server = app(ServerKey::class);
        $this->api('POST', 'auth/params', ['email' => 'visible@example.test'])->assertOk();

        $keys = DB::table('cache')->pluck('key')->all();

        $this->assertContains('rckeep-cache-'.$server->mac('throttle:params:ip', '127.0.0.1'), $keys);
        $this->assertContains('rckeep-cache-'.$server->mac('throttle:params:email', 'visible@example.test').'.'.$server->mac('throttle:params:ip', '127.0.0.1'), $keys);
    }

    public function test_a_window_is_not_extended_by_the_attempts_that_were_refused_in_it(): void
    {
        $this->freezeTime();
        config(['rckeep.throttle.address.max' => 2]);
        foreach (['a', 'b'] as $name) {
            $this->api('POST', 'auth/params', ['email' => "$name@example.test"])->assertOk();
        }
        $this->api('POST', 'auth/params', ['email' => 'c@example.test'])->assertStatus(429);

        $this->travel(400)->seconds();
        $this->api('POST', 'auth/params', ['email' => 'd@example.test'])->assertStatus(429);

        // 650 seconds after the first attempt the window of 600 is over, whatever was refused inside it.
        $this->travel(250)->seconds();
        $this->api('POST', 'auth/params', ['email' => 'e@example.test'])->assertOk();
    }

    public function test_the_retry_after_is_the_time_left_in_the_window_and_shrinks(): void
    {
        $this->freezeTime();
        config(['rckeep.throttle.address.max' => 1]);
        $this->api('POST', 'auth/params', ['email' => 'a@example.test'])->assertOk();
        $first = (int) $this->api('POST', 'auth/params', ['email' => 'b@example.test'])->assertStatus(429)->headers->get('Retry-After');

        $this->travel(100)->seconds();
        $later = (int) $this->api('POST', 'auth/params', ['email' => 'c@example.test'])->assertStatus(429)->headers->get('Retry-After');

        $this->assertSame($first - 100, $later);
        $this->assertGreaterThan(590, $first);
    }

    public function test_parameter_lookup_has_a_strict_limit_per_email_and_address_but_no_ceiling_per_email(): void
    {
        config(['rckeep.throttle.email_address.max' => 2, 'rckeep.throttle.email.max' => 1]);

        foreach (['203.0.113.1', '203.0.113.2', '203.0.113.3', '203.0.113.4'] as $address) {
            $this->withServerVariables(['REMOTE_ADDR' => $address]);
            $this->api('POST', 'auth/params', ['email' => 'owner@example.test'])->assertOk();
        }

        $this->api('POST', 'auth/params', ['email' => 'owner@example.test'])->assertOk();
        $this->api('POST', 'auth/params', ['email' => 'owner@example.test'])->assertStatus(429);
    }

    /**
     * @return array<string, array{0: string, 1: string, 2: string}> The endpoints that limit an email, with the body each takes
     */
    public static function emailLimited(): array
    {
        return [
            'login' => ['auth/login', 'login', 'login'],
            'recover' => ['auth/recover', 'recover', 'recover'],
        ];
    }

    #[DataProvider('emailLimited')]
    public function test_each_endpoint_limits_an_email_strictly_per_address_and_with_a_ceiling_across_addresses(string $path, string $kind, string $scope): void
    {
        $body = fn () => match ($kind) {
            'login' => ['email' => 'owner@example.test', 'auth_key' => $this->bytes()],
            'recover' => ['email' => 'owner@example.test', 'rec_auth' => $this->bytes()],
            'email' => ['email' => 'owner@example.test'],
        };
        config(['rckeep.throttle.email_address.max' => 2, 'rckeep.throttle.email' => ['max' => 4, 'reserved' => 0, 'most' => 1000, 'seconds' => 600], 'rckeep.mails.own' => 50, 'rckeep.mails.shared' => 50]);

        foreach (range(1, 2) as $ignored) {
            $this->assertNotSame(429, $this->api('POST', $path, $body())->getStatusCode());
        }
        $this->api('POST', $path, $body())->assertStatus(429);

        foreach (['203.0.113.1', '203.0.113.2'] as $address) {
            $this->withServerVariables(['REMOTE_ADDR' => $address]);
            $this->assertNotSame(429, $this->api('POST', $path, $body())->getStatusCode());
        }

        $this->withServerVariables(['REMOTE_ADDR' => '203.0.113.3']);
        $this->api('POST', $path, $body())->assertStatus(429);
        $this->assertNotEmpty($scope);
    }

    public function test_deleting_an_account_deletes_every_counter_kept_for_its_email_and_for_the_account(): void
    {
        $account = $this->createAccount('gone@example.test');
        $other = $this->createAccount('stays@example.test');
        foreach (['gone@example.test', 'stays@example.test'] as $email) {
            $acc = $email === 'gone@example.test' ? $account : $other;
            $this->api('POST', 'auth/params', ['email' => $email]);
            $this->api('POST', 'auth/login', ['email' => $email, 'auth_key' => $this->bytes()]);
            $this->api('POST', 'auth/recover', ['email' => $email, 'rec_auth' => $this->bytes()]);
            $challenge = $this->api('POST', 'auth/login', ['email' => $email, 'auth_key' => $acc['auth_key']])->json('challenge');
            $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => '000001']);
            $recover = $this->api('POST', 'auth/recover', ['email' => $email, 'rec_auth' => $acc['rec_auth']])->json('challenge');
            $this->api('POST', 'auth/recover/verify', ['challenge' => $recover, 'code' => '000001']);
            $this->api('PUT', 'account/password', ['current_auth_key' => $this->bytes(), 'kdf' => $acc['kdf'], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)], $acc['token']);
        }
        $server = app(ServerKey::class);
        $scopes = ['params', 'register', 'login', 'recover', 'mail:register', 'mail:login', 'mail:recover'];
        $mine = fn (string $email) => array_map(fn (string $scope) => 'rckeep-cache-'.$server->mac("throttle:$scope:email", $email), $scopes);
        $countOf = fn (array $prefixes) => DB::table('cache')->where(function ($q) use ($prefixes) {
            foreach ($prefixes as $prefix) {
                $q->orWhere('key', 'like', $prefix.'%');
            }
        })->count();
        $accountKey = fn (string $id) => 'rckeep-cache-'.$server->mac('throttle:password', $id);
        $this->assertGreaterThanOrEqual(7, $countOf($mine('gone@example.test')));
        $this->assertSame(1, DB::table('cache')->where('key', $accountKey($account['account_id']))->count());

        $this->assertSame(0, $this->artisan('account:delete', ['email' => 'gone@example.test', '--force' => true]));

        $this->assertSame(0, $countOf($mine('gone@example.test')));
        $this->assertSame(0, DB::table('cache')->where('key', $accountKey($account['account_id']))->count());
        $this->assertGreaterThanOrEqual(7, $countOf($mine('stays@example.test')));
        $this->assertSame(1, DB::table('cache')->where('key', $accountKey($other['account_id']))->count());
    }

    public function test_expired_counters_are_deleted_in_a_bounded_batch_after_the_response_and_never_before_it(): void
    {
        DB::table('cache')->insert(array_map(fn (int $i) => ['key' => "rckeep-cache-old-$i", 'value' => '1', 'expiration' => time() - 100], range(1, 450)));
        $kernel = app(Kernel::class);
        $request = Request::create('/v1/auth/params', 'POST', content: json_encode(['email' => 'a@example.test']), server: ['CONTENT_TYPE' => 'application/json', 'HTTP_ACCEPT' => 'application/json', 'HTTP_USER_AGENT' => 'Rckeep/0.3.0']);

        $response = $kernel->handle($request);

        $this->assertSame(450, DB::table('cache')->where('key', 'like', 'rckeep-cache-old-%')->count(), 'expired rows were deleted before the response left');

        $kernel->terminate($request, $response);

        $this->assertSame(250, DB::table('cache')->where('key', 'like', 'rckeep-cache-old-%')->count(), 'one request must delete one bounded batch of 200');
    }

    public function test_a_batch_stays_bounded_whatever_plan_the_database_picks(): void
    {
        DB::table('cache')->insert(array_map(fn (int $i) => ['key' => "rckeep-cache-old-$i", 'value' => '1', 'expiration' => time() - 100], range(1, 450)));
        DB::table('codes')->insert(array_map(fn (int $i) => ['purpose' => 'register', 'email' => "old$i@example.test", 'handle_hash' => "old-$i", 'code_hash' => 'x', 'expires_at' => now()->subHour(), 'created_at' => now()->subHour()], range(1, 450)));

        // A nested loop runs an IN subquery again for every outer row, and SKIP LOCKED then hands it a new batch each time.
        foreach (['enable_hashjoin', 'enable_mergejoin', 'enable_hashagg', 'enable_sort', 'enable_material', 'enable_memoize'] as $setting) {
            DB::statement("set local $setting = off");
        }

        app(Throttle::class)->prune();

        $this->assertSame(250, DB::table('cache')->where('key', 'like', 'rckeep-cache-old-%')->count());
        $this->assertSame(250, DB::table('codes')->count());
    }

    public function test_the_sweep_finds_expired_rows_by_an_index(): void
    {
        $definitions = fn (string $table) => DB::table('pg_indexes')->where('tablename', $table)->pluck('indexdef')->implode("\n");

        $this->assertStringContainsString('(expires_at)', $definitions('codes'));
        $this->assertStringContainsString('(expiration)', $definitions('cache'));
    }

    public function test_the_cache_key_has_an_index_that_serves_prefix_searches(): void
    {
        $definitions = DB::table('pg_indexes')->where('tablename', 'cache')->pluck('indexdef')->implode("\n");

        $this->assertStringContainsString('text_pattern_ops', $definitions);
    }

    public function test_a_decoy_code_row_is_gone_soon_after_it_expires_swept_with_the_counters_on_any_counted_request(): void
    {
        $this->createGoogleAccount('taken@example.test');
        $handle = $this->startRegistration('taken@example.test');
        $this->startRegistration('owner@example.test');
        $this->assertSame(2, DB::table('codes')->count());

        $this->travel(11)->minutes();
        $this->api('POST', 'auth/params', ['email' => 'a@example.test'])->assertOk();

        $this->assertSame(0, DB::table('codes')->count(), 'expired codes, decoys included, were not swept');
        $this->assertNotEmpty($handle);
    }

    public function test_expired_codes_are_swept_in_a_bounded_batch_after_the_response(): void
    {
        $now = now()->subHour();
        DB::table('codes')->insert(array_map(fn (int $i) => ['purpose' => 'register', 'email' => "old$i@example.test", 'handle_hash' => "old-$i", 'code_hash' => 'x', 'expires_at' => $now, 'created_at' => $now], range(1, 450)));
        $kernel = app(Kernel::class);
        $request = Request::create('/v1/auth/params', 'POST', content: json_encode(['email' => 'a@example.test']), server: ['CONTENT_TYPE' => 'application/json', 'HTTP_ACCEPT' => 'application/json', 'HTTP_USER_AGENT' => 'Rckeep/0.3.0']);

        $response = $kernel->handle($request);
        $this->assertSame(450, DB::table('codes')->count(), 'expired codes were deleted before the response left');

        $kernel->terminate($request, $response);

        $this->assertSame(250, DB::table('codes')->count());
    }

    public function test_a_sign_in_does_not_delete_expired_codes_itself(): void
    {
        $account = $this->createAccount();
        $old = now()->subHour();
        DB::table('codes')->insert(['purpose' => 'register', 'email' => 'old@example.test', 'handle_hash' => 'old-1', 'code_hash' => 'x', 'expires_at' => $old, 'created_at' => $old]);
        $kernel = app(Kernel::class);
        $request = Request::create('/v1/auth/login', 'POST', content: json_encode(['email' => $account['email'], 'auth_key' => $account['auth_key']]), server: ['CONTENT_TYPE' => 'application/json', 'HTTP_ACCEPT' => 'application/json', 'HTTP_USER_AGENT' => 'Rckeep/0.3.0']);
        DB::flushQueryLog();
        DB::enableQueryLog();

        $response = $kernel->handle($request);
        $statements = implode("\n", array_column(DB::getQueryLog(), 'query'));
        DB::disableQueryLog();

        $this->assertSame(200, $response->getStatusCode());
        $this->assertStringNotContainsString('delete from "codes"', $statements);
        $this->assertSame(1, DB::table('codes')->where('handle_hash', 'old-1')->count());
    }

    public function test_the_sweep_also_runs_on_a_request_that_is_refused(): void
    {
        config(['rckeep.throttle.address.max' => 1]);
        $this->api('POST', 'auth/params', ['email' => 'a@example.test'])->assertOk();
        DB::table('cache')->insert(['key' => 'rckeep-cache-stale', 'value' => '1', 'expiration' => time() - 100]);

        $this->api('POST', 'auth/params', ['email' => 'b@example.test'])->assertStatus(429);

        $this->assertSame(0, DB::table('cache')->where('key', 'rckeep-cache-stale')->count(), 'a refused request did not sweep');
    }

    public function test_an_ipv6_address_that_starts_with_ten_zero_bytes_is_still_counted_by_its_slash_64(): void
    {
        config(['rckeep.throttle.address.max' => 1]);

        $this->withServerVariables(['REMOTE_ADDR' => '::1']);
        $this->api('POST', 'auth/params', ['email' => 'a@example.test'])->assertOk();
        $this->withServerVariables(['REMOTE_ADDR' => '::2']);
        $this->api('POST', 'auth/params', ['email' => 'b@example.test'])->assertStatus(429);
    }

    public function test_an_ipv6_client_is_counted_under_its_slash_64_written_in_hexadecimal_after_v6(): void
    {
        $this->withServerVariables(['REMOTE_ADDR' => '2001:db8:1:2:ffff::7']);
        $this->api('POST', 'auth/params', ['email' => 'visible@example.test'])->assertOk();

        $this->assertContains('rckeep-cache-'.app(ServerKey::class)->mac('throttle:params:ip', 'v6:20010db800010002'), DB::table('cache')->pluck('key')->all());
    }

    public function test_a_refusal_always_asks_to_wait_at_least_a_second(): void
    {
        $this->freezeTime();
        config(['rckeep.throttle.address.max' => 1]);
        $this->api('POST', 'auth/params', ['email' => 'a@example.test'])->assertOk();

        // The last second of the window.
        $this->travel(599)->seconds();
        $this->api('POST', 'auth/params', ['email' => 'b@example.test'])->assertStatus(429)->assertHeader('Retry-After', '1');

        // A window that has no length at all, for an address not seen before.
        $this->withServerVariables(['REMOTE_ADDR' => '203.0.113.9']);
        config(['rckeep.throttle.address' => ['max' => 0, 'seconds' => 0]]);
        $this->api('POST', 'auth/params', ['email' => 'c@example.test'])->assertStatus(429)->assertHeader('Retry-After', '1');
    }
}
