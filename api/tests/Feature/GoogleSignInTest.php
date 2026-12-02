<?php

namespace Tests\Feature;

use App\Mail\CodeMail;
use App\Models\Account;
use App\Models\GoogleChallenge;
use App\Models\Grant;
use App\Providers\AppServiceProvider;
use App\Services\GoogleIdentity;
use App\Support\B64;
use Illuminate\Http\Client\ConnectionException;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Http;
use Illuminate\Support\Facades\Mail;
use Illuminate\Support\Str;
use PHPUnit\Framework\Attributes\DataProvider;
use RuntimeException;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * Signing in with Google: what an identity earns, and what is refused.
 */
class GoogleSignInTest extends TestCase
{
    use TalksToTheApi;

    public function test_the_client_id_is_shown_when_google_is_set_up(): void
    {
        $this->api('GET', 'auth/google')->assertOk()->assertExactJson(['client_id' => 'test-client.apps.googleusercontent.com']);
    }

    public function test_google_is_not_set_up_the_endpoint_says_so_and_the_button_is_not_shown(): void
    {
        config(['services.google.client_id' => null, 'services.google.client_secret' => null]);

        $this->api('GET', 'auth/google')->assertOk()->assertExactJson(['client_id' => null]);
        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(404)->assertExactJson(['error' => 'google_not_configured']);
        Http::assertNothingSent();
    }

    public function test_a_client_id_without_a_secret_is_not_a_google_client(): void
    {
        config(['services.google.client_secret' => '']);

        $this->api('GET', 'auth/google')->assertExactJson(['client_id' => null]);
    }

    public function test_the_code_is_redeemed_with_the_client_secret_the_verifier_and_the_redirect(): void
    {
        $this->standInGoogle();

        $this->api('POST', 'auth/google', $this->googleBody());

        Http::assertSent(fn ($request) => $request->url() === 'https://google.test/token'
            && $request['grant_type'] === 'authorization_code'
            && $request['code'] === 'authorization-code'
            && $request['code_verifier'] === str_repeat('v', 43)
            && $request['redirect_uri'] === 'http://127.0.0.1:51234/callback'
            && $request['client_id'] === 'test-client.apps.googleusercontent.com'
            && $request['client_secret'] === 'test-client-secret');
    }

    public function test_a_known_identity_gets_a_challenge_and_its_secret_and_nothing_of_the_account(): void
    {
        $account = $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $this->standInGoogle();

        $answer = $this->api('POST', 'auth/google', $this->googleBody())->assertOk();

        $this->assertSame(['status', 'challenge', 'secret', 'expires_in'], array_keys($answer->json()));
        $this->assertSame('challenge', $answer->json('status'));
        $this->assertSame(600, $answer->json('expires_in'));
        $this->assertStringNotContainsString($account['recovery_slot'], $answer->getContent());
        $this->assertStringNotContainsString($account['account_id'], $answer->getContent());
        Mail::assertNothingSent();
    }

    public function test_the_challenge_is_found_by_the_google_identity_and_never_by_address(): void
    {
        $this->createGoogleAccount('someone@example.test', 'google-sub-1');
        $this->standInGoogle(['email' => 'different@gmail.com']);

        $this->api('POST', 'auth/google', $this->googleBody())->assertOk()->assertJsonPath('status', 'challenge');
    }

    public function test_token_for_another_client_is_refused(): void
    {
        $this->standInGoogle(['aud' => 'someone-elses-client']);

        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403)->assertExactJson(['error' => 'google_token_invalid']);
    }

    public function test_an_expired_token_is_refused(): void
    {
        $this->standInGoogle(['exp' => now()->subMinute()->timestamp]);

        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403)->assertExactJson(['error' => 'google_token_invalid']);
    }

    public function test_a_token_with_another_nonce_is_refused(): void
    {
        $this->standInGoogle(['nonce' => 'planted']);

        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403)->assertExactJson(['error' => 'google_token_invalid']);
    }

    public function test_a_code_asked_for_at_another_server_is_refused_whatever_that_server_sends_on(): void
    {
        // Another server had the Mac sign in with this service's Google client, and passes on everything it was given.
        foreach (['https://evil.example', 'https://rckeep.test:8443', 'https://rckeep.test/', 'http://rckeep.test', ''] as $other) {
            $this->standInGoogle(['nonce' => GoogleIdentity::nonce($other, 'nonce-1')]);

            $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403)->assertExactJson(['error' => 'google_token_invalid']);
        }
        $this->assertSame(0, Grant::query()->count());
    }

    public function test_a_token_that_repeats_the_value_it_was_sent_is_refused(): void
    {
        // What was accepted before the nonce named a server.
        $this->standInGoogle(['nonce' => 'nonce-1']);

        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403)->assertExactJson(['error' => 'google_token_invalid']);
    }

    public function test_without_an_address_of_its_own_the_server_has_no_google(): void
    {
        config(['app.url' => 'http://localhost']);
        $this->standInGoogle(['nonce' => GoogleIdentity::nonce('', 'nonce-1')]);

        $this->api('GET', 'auth/google')->assertOk()->assertExactJson(['client_id' => null]);
        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(404)->assertExactJson(['error' => 'google_not_configured']);
    }

    public function test_a_token_without_a_nonce_is_refused(): void
    {
        $this->standInGoogle(['nonce' => null]);

        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403);
    }

    public function test_the_issuer_may_be_written_with_or_without_https_and_no_other_is_accepted(): void
    {
        foreach (['accounts.google.com', 'https://accounts.google.com'] as $issuer) {
            $this->standInGoogle(['iss' => $issuer]);
            $this->api('POST', 'auth/google', $this->googleBody())->assertOk();
        }

        $this->standInGoogle(['iss' => 'https://evil.example']);
        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403);
    }

    public function test_a_token_that_is_not_a_token_is_refused(): void
    {
        foreach (['not.a-jwt', 'a.!!!.c', 'a.'.B64::encode('[1,2]').'.c', 'only-one-part', ''] as $idToken) {
            $this->standInTokenEndpoint(Http::response(['id_token' => $idToken]));
            $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403)->assertExactJson(['error' => 'google_token_invalid']);
        }
    }

    public function test_an_answer_without_an_id_token_is_refused_as_a_bad_token(): void
    {
        $this->standInTokenEndpoint(Http::response(['access_token' => 'x']));

        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403)->assertExactJson(['error' => 'google_token_invalid']);
    }

    public function test_a_code_google_refuses_is_refused_and_an_unreachable_google_is_told_apart(): void
    {
        $this->standInGoogle(status: 400);
        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403)->assertExactJson(['error' => 'google_refused']);

        Http::fake([config('services.google.token_url') => fn () => throw new ConnectionException('down')]);
        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(503)->assertExactJson(['error' => 'google_unreachable']);
    }

    public function test_a_redirect_that_is_not_the_loopback_address_on_a_random_port_is_refused_before_google_is_asked(): void
    {
        $this->standInGoogle();

        foreach (['https://127.0.0.1:51234/cb', 'http://localhost:51234/cb', 'http://127.0.0.1/cb', 'http://127.0.0.1:80/cb', 'http://127.0.0.2:51234/cb', 'http://evil.example:51234/cb', 'http://user@127.0.0.1:51234/cb', 'http://127.0.0.1.evil.example:51234/'] as $redirect) {
            $this->api('POST', 'auth/google', $this->googleBody(['redirect' => $redirect]))->assertStatus(422)->assertExactJson(['error' => 'invalid_redirect']);
        }

        Http::assertNothingSent();
    }

    public function test_the_google_token_is_kept_nowhere(): void
    {
        $this->standInGoogle();
        $this->api('POST', 'auth/google', $this->googleBody(['code' => 'code-to-forget']))->assertOk();

        $dump = json_encode(collect(['accounts', 'codes', 'grants', 'google_challenges', 'personal_access_tokens', 'vault_items', 'cache'])->map(fn ($t) => DB::table($t)->get()));

        $this->assertStringNotContainsString('google-access-token-secret', $dump);
        $this->assertStringNotContainsString('code-to-forget', $dump);
    }

    public function test_same_address_other_google_account_gets_no_challenge_and_is_not_connected(): void
    {
        $this->createAccount('owner@gmail.com');
        $this->standInGoogle(['sub' => 'a-different-google-account']);

        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403)->assertExactJson(['error' => 'address_has_account']);

        $this->assertNull(Account::query()->sole()->google_sub);
        $this->assertSame(0, GoogleChallenge::query()->count());
    }

    public function test_an_unknown_gmail_identity_gets_a_registration_grant_that_holds_its_identity(): void
    {
        $this->standInGoogle(['sub' => 'new-sub', 'email' => 'New.Owner@gmail.com']);

        $answer = $this->api('POST', 'auth/google', $this->googleBody())->assertOk();

        $this->assertSame('registration', $answer->json('status'));
        $this->assertSame('new.owner@gmail.com', $answer->json('email'));

        $secrets = $this->secrets('ignored@example.test');
        $body = $this->registrationBody($secrets, $answer->json('grant'));
        unset($body['kdf'], $body['auth_key'], $body['password_slot']);
        $this->api('POST', 'auth/register', $body)->assertCreated();

        $account = Account::query()->sole();
        $this->assertSame('new.owner@gmail.com', $account->email);
        $this->assertSame('new-sub', $account->google_sub);
        $this->assertNull($account->password_verifier);
        $this->assertNull($account->password_slot);
    }

    public function test_a_workspace_address_is_vouched_for_by_its_hd_claim(): void
    {
        $this->standInGoogle(['email' => 'boss@firm.example', 'hd' => 'firm.example']);

        $this->api('POST', 'auth/google', $this->googleBody())->assertOk()->assertJsonPath('status', 'registration');
    }

    public function test_an_address_google_does_not_vouch_for_gets_only_a_pending_handle_and_a_mailed_code(): void
    {
        $this->standInGoogle(['email' => 'me@own-domain.example']);

        $answer = $this->api('POST', 'auth/google', $this->googleBody())->assertOk();

        $this->assertSame(['status', 'handle', 'email'], array_keys($answer->json()));
        $this->assertSame('pending', $answer->json('status'));
        Mail::assertSent(CodeMail::class, fn (CodeMail $m) => $m->hasTo('me@own-domain.example'));
        $this->assertSame(0, Account::query()->count());
        $this->assertSame(0, DB::table('grants')->count());
    }

    public function test_an_unverified_gmail_address_is_not_vouched_for_either(): void
    {
        $this->standInGoogle(['email_verified' => false]);

        $this->api('POST', 'auth/google', $this->googleBody())->assertOk()->assertJsonPath('status', 'pending');
    }

    public function test_the_pending_handle_and_the_mailed_code_turn_into_the_grant_that_holds_the_identity(): void
    {
        $this->standInGoogle(['email' => 'me@own-domain.example', 'sub' => 'pending-sub']);
        $pending = $this->api('POST', 'auth/google', $this->googleBody())->json('handle');

        $grant = $this->api('POST', 'auth/register/verify', ['handle' => $pending, 'code' => $this->codeFor('me@own-domain.example')])->assertOk()->json('grant');

        $body = $this->registrationBody($this->secrets('x@example.test'), $grant);
        unset($body['kdf'], $body['auth_key'], $body['password_slot']);
        $this->api('POST', 'auth/register', $body)->assertCreated();
        $this->assertSame(['me@own-domain.example', 'pending-sub'], [Account::query()->sole()->email, Account::query()->sole()->google_sub]);
    }

    public function test_the_code_of_a_pending_handle_does_not_work_by_address_nor_for_another_handle(): void
    {
        $this->standInGoogle(['email' => 'me@own-domain.example']);
        $pending = $this->api('POST', 'auth/google', $this->googleBody())->json('handle');
        $code = $this->codeFor('me@own-domain.example');

        $this->api('POST', 'auth/register/verify', ['email' => 'me@own-domain.example', 'code' => $code])->assertStatus(422);
        $this->api('POST', 'auth/register/verify', ['handle' => $this->bytes(), 'code' => $code])->assertStatus(403);
        $this->api('POST', 'auth/register/verify', ['handle' => $pending, 'code' => $code])->assertOk();
    }

    public function test_the_answer_for_an_unvouched_address_is_the_same_whether_or_not_a_mail_went(): void
    {
        $this->createAccount('taken@own-domain.example');
        config(['rckeep.registration.open' => false]);
        $answers = [];

        foreach (['taken@own-domain.example', 'unlisted@own-domain.example'] as $email) {
            Mail::fake();
            $this->standInGoogle(['email' => $email]);
            $answers[] = $this->api('POST', 'auth/google', $this->googleBody())->assertOk();
            Mail::assertNothingSent();
        }

        $this->assertSame(array_keys($answers[0]->json()), array_keys($answers[1]->json()));
        $this->assertSame('pending', $answers[0]->json('status'));
        $this->assertSame('pending', $answers[1]->json('status'));
        $this->assertSame(43, strlen($answers[0]->json('handle')));
        $this->assertSame(43, strlen($answers[1]->json('handle')));
    }

    public function test_a_pending_handle_nobody_mailed_for_gives_the_refusal_of_a_wrong_code(): void
    {
        config(['rckeep.registration.open' => false]);
        $this->standInGoogle(['email' => 'unlisted@own-domain.example']);
        $pending = $this->api('POST', 'auth/google', $this->googleBody())->json('handle');

        $this->api('POST', 'auth/register/verify', ['handle' => $pending, 'code' => '12345678'])->assertStatus(403)->assertExactJson(['error' => 'invalid_code']);
    }

    public function test_sign_up_not_open_for_a_vouched_address_creates_nothing_and_says_so(): void
    {
        config(['rckeep.registration.open' => false, 'rckeep.registration.emails' => []]);
        $this->standInGoogle();

        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403)->assertExactJson(['error' => 'registration_closed']);

        $this->assertSame(0, DB::table('grants')->count());
    }

    public function test_a_listed_address_may_create_its_account_with_google_while_registration_is_closed(): void
    {
        config(['rckeep.registration.open' => false, 'rckeep.registration.emails' => ['owner@gmail.com']]);
        $this->standInGoogle();

        $this->api('POST', 'auth/google', $this->googleBody())->assertOk()->assertJsonPath('status', 'registration');
    }

    public function test_a_google_registration_grant_is_single_use_and_lives_thirty_minutes(): void
    {
        $this->standInGoogle();
        $grant = $this->api('POST', 'auth/google', $this->googleBody())->json('grant');
        $body = $this->registrationBody($this->secrets('x@example.test'), $grant);
        unset($body['kdf'], $body['auth_key'], $body['password_slot']);
        $this->api('POST', 'auth/register', $body)->assertCreated();

        $this->api('POST', 'auth/register', ['account_id' => (string) Str::uuid()] + $body)->assertStatus(403);

        $this->standInGoogle(['sub' => 'other', 'email' => 'other@gmail.com']);
        $late = $this->api('POST', 'auth/google', $this->googleBody())->json('grant');
        $this->travel(31)->minutes();
        $lateBody = $this->registrationBody($this->secrets('y@example.test'), $late);
        unset($lateBody['kdf'], $lateBody['auth_key'], $lateBody['password_slot']);
        $this->api('POST', 'auth/register', $lateBody)->assertStatus(403);
    }

    public function test_google_throttles_an_address_that_keeps_asking(): void
    {
        $this->standInGoogle(status: 400);

        foreach (range(1, config('rckeep.throttle.address.max')) as $ignored) {
            $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403);
        }

        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(429)->assertHeader('Retry-After');
    }

    public function test_the_stand_in_token_endpoint_is_refused_at_boot_in_production(): void
    {
        $this->app['env'] = 'production';
        config(['services.google.token_url' => 'https://google.test/token']);

        $this->expectException(RuntimeException::class);

        (new AppServiceProvider($this->app))->boot();
    }

    public function test_googles_own_endpoint_is_accepted_in_production_and_any_in_other_environments(): void
    {
        $this->app['env'] = 'production';
        config(['services.google.token_url' => 'https://oauth2.googleapis.com/token', 'mail.default' => 'smtp']);
        (new AppServiceProvider($this->app))->boot();

        $this->app['env'] = 'testing';
        config(['services.google.token_url' => 'https://google.test/token']);
        (new AppServiceProvider($this->app))->boot();

        $this->assertTrue(true);
    }

    /**
     * Lists the members of the browser part's result the service cannot do without.
     *
     * @return array<string, array{0: string}> The member
     */
    public static function codeMembers(): array
    {
        return ['code' => ['code'], 'verifier' => ['verifier'], 'redirect' => ['redirect'], 'nonce' => ['nonce']];
    }

    #[DataProvider('codeMembers')]
    public function test_a_request_without_a_member_is_refused_with_422_and_google_is_not_asked(string $member): void
    {
        $this->standInGoogle();
        $body = $this->googleBody();
        unset($body[$member]);

        $this->api('POST', 'auth/google', $body)->assertStatus(422)->assertExactJson(['error' => 'validation_failed']);
        Http::assertNothingSent();
    }

    public function test_the_name_of_the_new_mac_is_kept_as_sent_and_is_mac_when_it_is_null_or_left_out(): void
    {
        $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $this->standInGoogle();
        $withoutName = $this->googleBody();
        unset($withoutName['name']);

        foreach (["Maria's Mac" => $this->googleBody(['name' => "Maria's Mac"]), 'Mac' => $this->googleBody(['name' => null])] as $expected => $body) {
            $id = $this->api('POST', 'auth/google', $body)->assertOk()->json('challenge');
            $this->assertSame($expected, GoogleChallenge::query()->findOrFail($id)->mac_name);
        }

        $id = $this->api('POST', 'auth/google', $withoutName)->assertOk()->json('challenge');
        $this->assertSame('Mac', GoogleChallenge::query()->findOrFail($id)->mac_name);
    }

    public function test_google_is_given_ten_seconds_to_answer(): void
    {
        $seen = null;
        $this->standInTokenEndpoint(function ($request, array $options) use (&$seen) {
            $seen = $options['timeout'];

            return Http::response(['id_token' => $this->idToken()]);
        });

        $this->api('POST', 'auth/google', $this->googleBody())->assertOk();

        $this->assertSame(10, $seen);
    }

    public function test_a_token_that_expires_this_very_second_is_refused_and_one_a_second_later_is_taken(): void
    {
        $this->freezeTime();

        $this->standInGoogle(['exp' => now()->timestamp]);
        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403)->assertExactJson(['error' => 'google_token_invalid']);

        $this->standInGoogle(['exp' => now()->timestamp + 1]);
        $this->api('POST', 'auth/google', $this->googleBody())->assertOk();
    }

    public function test_a_subject_of_255_characters_is_taken_and_one_of_256_or_none_is_refused(): void
    {
        foreach ([255 => 200, 256 => 403, 0 => 403] as $length => $status) {
            $this->standInGoogle(['sub' => str_repeat('s', $length)]);

            $this->api('POST', 'auth/google', $this->googleBody())->assertStatus($status);
        }
    }

    public function test_an_address_whose_verification_google_does_not_state_is_not_vouched_for(): void
    {
        $this->standInGoogle(['email_verified' => null]);

        $this->api('POST', 'auth/google', $this->googleBody())->assertOk()->assertJsonPath('status', 'pending');
    }

    public function test_a_redirect_on_the_first_unprivileged_port_is_taken_and_the_last_privileged_one_is_not(): void
    {
        $this->standInGoogle();

        $this->api('POST', 'auth/google', $this->googleBody(['redirect' => 'http://127.0.0.1:1024/cb']))->assertOk();
        $this->api('POST', 'auth/google', $this->googleBody(['redirect' => 'http://127.0.0.1:1023/cb']))->assertStatus(422)->assertExactJson(['error' => 'invalid_redirect']);
    }
}
