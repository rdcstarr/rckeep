<?php

namespace Tests\Feature;

use App\Mail\CodeMail;
use App\Models\Account;
use App\Models\GoogleChallenge;
use App\Providers\AppServiceProvider;
use App\Services\GitHubIdentity;
use Illuminate\Http\Client\ConnectionException;
use Illuminate\Http\Client\Request;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Http;
use Illuminate\Support\Facades\Mail;
use PHPUnit\Framework\Attributes\DataProvider;
use RuntimeException;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * Signing in with GitHub: what an identity earns, and what is refused.
 */
class GitHubSignInTest extends TestCase
{
    use TalksToTheApi;

    /**
     * Lists the requests the service has made to GitHub, in order, as `METHOD path`.
     *
     * @return list<string> The calls
     */
    private function calls(): array
    {
        return Http::recorded()->map(fn (array $pair): string => $pair[0]->method().' '.parse_url($pair[0]->url(), PHP_URL_PATH))->values()->all();
    }

    public function test_the_client_id_is_shown_when_github_is_set_up(): void
    {
        $this->api('GET', 'auth/github')->assertOk()->assertExactJson(['client_id' => 'test-github-client']);
    }

    public function test_github_is_not_set_up_the_endpoint_says_so_and_the_button_is_not_shown(): void
    {
        config(['services.github.client_id' => null, 'services.github.client_secret' => null]);

        $this->api('GET', 'auth/github')->assertOk()->assertExactJson(['client_id' => null]);
        $this->api('POST', 'auth/github', $this->githubBody())->assertStatus(404)->assertExactJson(['error' => 'github_not_configured']);
        Http::assertNothingSent();
    }

    public function test_a_client_id_without_a_secret_is_not_a_github_client(): void
    {
        config(['services.github.client_secret' => '']);

        $this->api('GET', 'auth/github')->assertExactJson(['client_id' => null]);
    }

    public function test_without_an_address_of_its_own_the_server_has_no_github(): void
    {
        config(['app.url' => 'http://localhost']);

        $this->api('GET', 'auth/github')->assertOk()->assertExactJson(['client_id' => null]);
        $this->api('POST', 'auth/github', $this->githubBody())->assertStatus(404)->assertExactJson(['error' => 'github_not_configured']);
    }

    public function test_the_code_is_redeemed_with_the_secret_the_verifier_made_for_this_server_and_the_redirect(): void
    {
        $this->standInGitHub();

        $this->api('POST', 'auth/github', $this->githubBody())->assertOk();

        Http::assertSent(fn (Request $request) => $request->url() === 'https://github.com/login/oauth/access_token'
            && $request->hasHeader('Accept', 'application/json')
            && $request['client_id'] === 'test-github-client'
            && $request['client_secret'] === 'test-github-secret'
            && $request['code'] === 'authorization-code'
            && $request['redirect_uri'] === 'http://127.0.0.1:51234/callback'
            && $request['code_verifier'] === GitHubIdentity::verifier('https://rckeep.test', $this->githubSeed()));
    }

    public function test_the_api_is_asked_for_the_user_and_the_addresses_with_a_user_agent_and_then_the_token_is_revoked(): void
    {
        $this->standInGitHub();

        $this->api('POST', 'auth/github', $this->githubBody())->assertOk();

        $this->assertSame(['POST /login/oauth/access_token', 'GET /user', 'GET /user/emails', 'DELETE /applications/test-github-client/token'], $this->calls());
        Http::assertSent(fn (Request $request) => $request->method() === 'GET' && $request->hasHeader('User-Agent', 'Rckeep') && $request->hasHeader('Accept', 'application/vnd.github+json') && $request->hasHeader('Authorization', 'Bearer '.self::GITHUB_TOKEN));
        Http::assertSent(fn (Request $request) => $request->method() === 'DELETE'
            && $request->hasHeader('Authorization', 'Basic '.base64_encode('test-github-client:test-github-secret'))
            && $request->data() === ['access_token' => self::GITHUB_TOKEN]);
    }

    public function test_every_call_to_github_is_given_ten_seconds(): void
    {
        $this->standInGitHub();

        $this->api('POST', 'auth/github', $this->githubBody())->assertOk();

        $this->assertSame([10, 10, 10, 10], $this->githubTimeouts);
    }

    public function test_a_known_identity_gets_a_challenge_and_its_secret_and_nothing_of_the_account(): void
    {
        $account = $this->createGitHubAccount('owner@example.test', '583231');
        $this->standInGitHub();

        $answer = $this->api('POST', 'auth/github', $this->githubBody())->assertOk();

        $this->assertSame(['status', 'challenge', 'secret', 'expires_in'], array_keys($answer->json()));
        $this->assertSame('challenge', $answer->json('status'));
        $this->assertSame(600, $answer->json('expires_in'));
        $this->assertStringNotContainsString($account['recovery_slot'], $answer->getContent());
        $this->assertStringNotContainsString($account['account_id'], $answer->getContent());
        $this->assertSame('583231', GoogleChallenge::query()->sole()->github_id);
        $this->assertNull(GoogleChallenge::query()->sole()->google_sub);
        Mail::assertNothingSent();
    }

    public function test_the_challenge_is_found_by_the_github_identity_and_never_by_address(): void
    {
        $this->createGitHubAccount('someone@example.test', '583231');
        $this->standInGitHub(['emails' => [['email' => 'different@example.test', 'primary' => true, 'verified' => true]]]);

        $this->api('POST', 'auth/github', $this->githubBody())->assertOk()->assertJsonPath('status', 'challenge');
    }

    public function test_the_numeric_identifier_is_kept_as_text_and_a_google_subject_that_looks_like_it_is_another_identity(): void
    {
        $this->createGoogleAccount('owner@gmail.com', '583231');
        $this->standInGitHub();

        $this->api('POST', 'auth/github', $this->githubBody())->assertOk()->assertJsonPath('status', 'pending');
    }

    public function test_a_code_asked_for_at_another_server_is_refused_because_the_verifier_made_from_its_seed_differs(): void
    {
        // Another server had the Mac sign in with this service's GitHub client, and passes on the code and the seed it was given.
        foreach (['https://evil.example', 'https://rckeep.test:8443', 'https://rckeep.test/', 'http://rckeep.test', ''] as $other) {
            $this->standInGitHub(['origin' => $other]);

            $this->api('POST', 'auth/github', $this->githubBody())->assertStatus(403)->assertExactJson(['error' => 'github_refused']);
            $this->assertNotContains('GET /user', $this->calls());
        }
        $this->assertSame(0, DB::table('codes')->count());
    }

    public function test_a_seed_the_mac_did_not_use_is_refused_too(): void
    {
        $this->standInGitHub(['seed' => str_repeat('x', 43)]);

        $this->api('POST', 'auth/github', $this->githubBody())->assertStatus(403)->assertExactJson(['error' => 'github_refused']);
    }

    /**
     * Lists the answers of a token endpoint that has given no token.
     *
     * @return array<string, array{0: int, 1: string|array<string, string>}> The status and the body
     */
    public static function noToken(): array
    {
        return [
            'an error with status 200, as GitHub reports a bad code' => [200, ['error' => 'bad_verification_code', 'error_description' => 'The code passed is incorrect or expired.']],
            'incorrect client credentials, status 200' => [200, ['error' => 'incorrect_client_credentials']],
            'an error status' => [400, ['error' => 'bad_verification_code']],
            'a server error' => [500, 'oops'],
            'an empty token' => [200, ['access_token' => '']],
            'a token that is not text' => [200, ['access_token' => 12345]],
            'nothing' => [200, []],
            'something that is not JSON' => [200, 'access_token=abc&scope=user%3Aemail'],
        ];
    }

    /**
     * @param  string|array<string, string>  $body  What the token endpoint answers
     */
    #[DataProvider('noToken')]
    public function test_any_answer_without_an_access_token_is_refused_and_nothing_else_is_asked(int $status, string|array $body): void
    {
        $this->standInGitHub(['token' => Http::response($body, $status)]);

        $this->api('POST', 'auth/github', $this->githubBody())->assertStatus(403)->assertExactJson(['error' => 'github_refused']);

        $this->assertSame(['POST /login/oauth/access_token'], $this->calls());
    }

    public function test_an_unreachable_github_is_told_apart_at_every_call(): void
    {
        $this->standInGitHub(['token' => fn () => throw new ConnectionException('down')]);
        $this->api('POST', 'auth/github', $this->githubBody())->assertStatus(503)->assertExactJson(['error' => 'github_unreachable']);

        $this->standInGitHub(['stubs' => [config('services.github.api_url').'/user' => fn () => throw new ConnectionException('down')]]);
        $this->api('POST', 'auth/github', $this->githubBody())->assertStatus(503)->assertExactJson(['error' => 'github_unreachable']);
        // The token it had was still revoked, or tried to be.
        $this->assertContains('DELETE /applications/test-github-client/token', $this->calls());
    }

    public function test_a_user_github_will_not_give_is_refused(): void
    {
        foreach ([['user' => 401], ['user' => 500], ['id' => 'not-a-number'], ['id' => null], ['id' => 12.5]] as $over) {
            $this->standInGitHub($over);

            $this->api('POST', 'auth/github', $this->githubBody())->assertStatus(403)->assertExactJson(['error' => 'github_refused']);
        }
    }

    public function test_addresses_github_will_not_give_are_refused(): void
    {
        $this->standInGitHub(['stubs' => [config('services.github.api_url').'/user/emails' => Http::response(['message' => 'Requires authentication'], 401)]]);

        $this->api('POST', 'auth/github', $this->githubBody())->assertStatus(403)->assertExactJson(['error' => 'github_refused']);
    }

    /**
     * Lists the address lists that have no primary and verified address.
     *
     * @return array<string, array{0: list<array<string, mixed>>}> The entries `/user/emails` answers with
     */
    public static function noAddress(): array
    {
        return [
            'none at all' => [[]],
            'no primary one' => [[['email' => 'a@example.test', 'primary' => false, 'verified' => true]]],
            'a primary one that is not verified' => [[['email' => 'a@example.test', 'primary' => true, 'verified' => false], ['email' => 'b@example.test', 'primary' => false, 'verified' => true]]],
            'a primary one that is not stated verified' => [[['email' => 'a@example.test', 'primary' => true]]],
            'a primary verified one that is no address' => [[['email' => 'not an address', 'primary' => true, 'verified' => true]]],
            'flags as text' => [[['email' => 'a@example.test', 'primary' => 'true', 'verified' => 'true']]],
        ];
    }

    /**
     * @param  list<array<string, mixed>>  $emails  The entries `/user/emails` answers with
     */
    #[DataProvider('noAddress')]
    public function test_an_account_without_a_primary_verified_address_is_refused_and_signs_nobody_in(array $emails): void
    {
        $this->createGitHubAccount('owner@example.test', '583231');
        $this->standInGitHub(['emails' => $emails]);

        $this->api('POST', 'auth/github', $this->githubBody())->assertStatus(403)->assertExactJson(['error' => 'github_no_email']);

        $this->assertSame(0, GoogleChallenge::query()->count());
        Mail::assertNothingSent();
    }

    public function test_the_token_is_revoked_even_when_the_sign_in_is_refused(): void
    {
        $this->standInGitHub(['emails' => []]);

        $this->api('POST', 'auth/github', $this->githubBody())->assertStatus(403)->assertExactJson(['error' => 'github_no_email']);

        $this->assertContains('DELETE /applications/test-github-client/token', $this->calls());
    }

    public function test_a_failed_revocation_changes_nothing_for_the_person_signing_in(): void
    {
        $this->createGitHubAccount('owner@example.test', '583231');

        foreach ([500, 404, 401] as $status) {
            $this->standInGitHub(['revoke' => $status]);

            $this->api('POST', 'auth/github', $this->githubBody())->assertOk()->assertJsonPath('status', 'challenge');
        }

        $this->standInGitHub(['stubs' => [config('services.github.api_url').'/applications/*' => fn () => throw new ConnectionException('down')]]);
        $this->api('POST', 'auth/github', $this->githubBody())->assertOk()->assertJsonPath('status', 'challenge');
    }

    public function test_a_redirect_that_is_not_the_loopback_address_on_a_random_port_is_refused_before_github_is_asked(): void
    {
        $this->standInGitHub();

        foreach (['https://127.0.0.1:51234/cb', 'http://localhost:51234/cb', 'http://127.0.0.1/cb', 'http://127.0.0.1:80/cb', 'http://127.0.0.2:51234/cb', 'http://evil.example:51234/cb', 'http://user@127.0.0.1:51234/cb', 'http://127.0.0.1.evil.example:51234/'] as $redirect) {
            $this->api('POST', 'auth/github', $this->githubBody(['redirect' => $redirect]))->assertStatus(422)->assertExactJson(['error' => 'invalid_redirect']);
        }

        Http::assertNothingSent();
    }

    public function test_the_github_token_and_code_are_kept_nowhere(): void
    {
        $this->standInGitHub();
        $this->api('POST', 'auth/github', $this->githubBody(['code' => 'code-to-forget']))->assertOk();

        $dump = json_encode(collect(['accounts', 'codes', 'grants', 'google_challenges', 'personal_access_tokens', 'vault_items', 'cache'])->map(fn ($t) => DB::table($t)->get()));

        $this->assertStringNotContainsString(self::GITHUB_TOKEN, $dump);
        $this->assertStringNotContainsString('code-to-forget', $dump);
    }

    public function test_an_unknown_identity_always_gets_a_pending_handle_and_a_mailed_code_never_a_grant(): void
    {
        $this->standInGitHub();

        $answer = $this->api('POST', 'auth/github', $this->githubBody())->assertOk();

        $this->assertSame(['status', 'handle', 'email'], array_keys($answer->json()));
        $this->assertSame('pending', $answer->json('status'));
        $this->assertSame('octocat@example.test', $answer->json('email'));
        Mail::assertSent(CodeMail::class, fn (CodeMail $m) => $m->hasTo('octocat@example.test'));
        $this->assertSame(0, Account::query()->count());
        $this->assertSame(0, DB::table('grants')->count());
    }

    public function test_a_gmail_address_is_not_vouched_for_by_github_either(): void
    {
        $this->standInGitHub(['emails' => [['email' => 'someone@gmail.com', 'primary' => true, 'verified' => true]]]);

        $this->api('POST', 'auth/github', $this->githubBody())->assertOk()->assertJsonPath('status', 'pending');
        $this->assertSame(0, DB::table('grants')->count());
    }

    public function test_the_pending_handle_and_the_mailed_code_turn_into_a_grant_that_creates_an_account_with_that_github_identity_and_no_password(): void
    {
        $this->standInGitHub(['id' => 777, 'emails' => [['email' => 'me@own-domain.example', 'primary' => true, 'verified' => true]]]);
        $pending = $this->api('POST', 'auth/github', $this->githubBody())->json('handle');

        $grant = $this->api('POST', 'auth/register/verify', ['handle' => $pending, 'code' => $this->codeFor('me@own-domain.example')])->assertOk()->json('grant');

        $body = $this->registrationBody($this->secrets('x@example.test'), $grant);
        unset($body['kdf'], $body['auth_key'], $body['password_slot']);
        $this->api('POST', 'auth/register', $body)->assertCreated();

        $account = Account::query()->sole();
        $this->assertSame(['me@own-domain.example', '777', null, null], [$account->email, $account->github_id, $account->google_sub, $account->password_verifier]);
        $this->assertNull($account->password_slot);

        // It signs in from then on, by its identifier and not by its address.
        $this->standInGitHub(['id' => 777, 'emails' => [['email' => 'other@example.test', 'primary' => true, 'verified' => true]]]);
        $this->api('POST', 'auth/github', $this->githubBody())->assertOk()->assertJsonPath('status', 'challenge');
    }

    public function test_an_account_made_with_github_cannot_be_made_with_a_password_and_one_with_a_password_not_without(): void
    {
        $this->standInGitHub();
        $pending = $this->api('POST', 'auth/github', $this->githubBody())->json('handle');
        $grant = $this->api('POST', 'auth/register/verify', ['handle' => $pending, 'code' => $this->codeFor('octocat@example.test')])->json('grant');

        $this->api('POST', 'auth/register', $this->registrationBody($this->secrets('x@example.test'), $grant))->assertStatus(422);
        $this->assertSame(0, Account::query()->count());
    }

    public function test_the_answer_for_an_address_with_an_account_is_the_same_as_for_one_without_and_no_mail_goes_to_it(): void
    {
        $this->createAccount('taken@own-domain.example');
        $answers = [];

        foreach (['taken@own-domain.example', 'free@own-domain.example'] as $email) {
            Mail::fake();
            $this->standInGitHub(['id' => 4242, 'emails' => [['email' => $email, 'primary' => true, 'verified' => true]]]);
            $answers[] = $this->api('POST', 'auth/github', $this->githubBody())->assertOk();

            $taken = $email === 'taken@own-domain.example';
            $taken ? Mail::assertNothingSent() : Mail::assertSent(CodeMail::class, fn (CodeMail $m) => $m->hasTo($email));
        }

        $this->assertSame(array_keys($answers[0]->json()), array_keys($answers[1]->json()));
        $this->assertSame('pending', $answers[0]->json('status'));
        $this->assertSame('pending', $answers[1]->json('status'));
        $this->assertSame(43, strlen($answers[0]->json('handle')));
        $this->assertSame(1, Account::query()->count());
        $this->assertNull(Account::query()->sole()->github_id);
    }

    public function test_same_address_other_github_account_gets_no_challenge_and_is_not_connected(): void
    {
        $this->createGitHubAccount('owner@example.test', '583231');
        $this->standInGitHub(['id' => 999, 'emails' => [['email' => 'owner@example.test', 'primary' => true, 'verified' => true]]]);

        $this->api('POST', 'auth/github', $this->githubBody())->assertOk()->assertJsonPath('status', 'pending');

        $this->assertSame('583231', Account::query()->sole()->github_id);
        $this->assertSame(0, GoogleChallenge::query()->count());
        Mail::assertNothingSent();
    }

    public function test_a_closed_registration_is_not_told_either(): void
    {
        config(['rckeep.registration.open' => false, 'rckeep.registration.emails' => []]);
        $this->standInGitHub();

        $answer = $this->api('POST', 'auth/github', $this->githubBody())->assertOk();

        $this->assertSame('pending', $answer->json('status'));
        Mail::assertNothingSent();
        $this->api('POST', 'auth/register/verify', ['handle' => $answer->json('handle'), 'code' => '12345678'])->assertStatus(403)->assertExactJson(['error' => 'invalid_code']);
    }

    public function test_a_listed_address_gets_a_mailed_code_while_registration_is_closed(): void
    {
        config(['rckeep.registration.open' => false, 'rckeep.registration.emails' => ['octocat@example.test']]);
        $this->standInGitHub();

        $this->api('POST', 'auth/github', $this->githubBody())->assertOk()->assertJsonPath('status', 'pending');

        Mail::assertSent(CodeMail::class, fn (CodeMail $m) => $m->hasTo('octocat@example.test'));
    }

    public function test_the_code_of_a_pending_handle_does_not_work_by_address_nor_for_another_handle(): void
    {
        $this->standInGitHub();
        $pending = $this->api('POST', 'auth/github', $this->githubBody())->json('handle');
        $code = $this->codeFor('octocat@example.test');

        $this->api('POST', 'auth/register/verify', ['email' => 'octocat@example.test', 'code' => $code])->assertStatus(422);
        $this->api('POST', 'auth/register/verify', ['handle' => $this->bytes(), 'code' => $code])->assertStatus(403);
        $this->api('POST', 'auth/register/verify', ['handle' => $pending, 'code' => $code])->assertOk();
    }

    public function test_github_throttles_an_address_that_keeps_asking_and_google_is_counted_apart(): void
    {
        $this->standInGitHub(['token' => Http::response(['error' => 'bad_verification_code'])]);

        foreach (range(1, config('rckeep.throttle.address.max')) as $ignored) {
            $this->api('POST', 'auth/github', $this->githubBody())->assertStatus(403);
        }

        $this->api('POST', 'auth/github', $this->githubBody())->assertStatus(429)->assertHeader('Retry-After');

        $this->standInGoogle();
        $this->api('POST', 'auth/google', $this->googleBody())->assertOk();
    }

    public function test_the_stand_in_endpoints_are_refused_at_boot_in_production(): void
    {
        foreach ([['https://github.test/token', 'https://api.github.com'], ['https://github.com/login/oauth/access_token', 'https://github.test'], ['https://github.test/token', 'https://github.test']] as [$token, $api]) {
            $this->app['env'] = 'production';
            config(['mail.default' => 'smtp', 'services.google.token_url' => 'https://oauth2.googleapis.com/token', 'services.github.token_url' => $token, 'services.github.api_url' => $api]);

            try {
                (new AppServiceProvider($this->app))->boot();
                $this->fail("$token and $api were accepted in production.");
            } catch (RuntimeException $e) {
                $this->assertStringContainsString('GITHUB_', $e->getMessage());
            }
        }
    }

    public function test_a_configuration_cached_before_github_still_boots_in_production_and_offers_no_github(): void
    {
        $this->app['env'] = 'production';
        $services = config('services');
        unset($services['github']);
        $services['google']['token_url'] = 'https://oauth2.googleapis.com/token';
        config(['mail.default' => 'smtp', 'services' => $services]);

        (new AppServiceProvider($this->app))->boot();

        $this->app['env'] = 'testing';
        $this->api('GET', 'auth/github')->assertOk()->assertExactJson(['client_id' => null]);
        $this->api('POST', 'auth/github', $this->githubBody())->assertStatus(404)->assertExactJson(['error' => 'github_not_configured']);
    }

    public function test_githubs_own_endpoints_are_accepted_in_production_and_any_in_other_environments(): void
    {
        $this->app['env'] = 'production';
        config(['mail.default' => 'smtp', 'services.google.token_url' => 'https://oauth2.googleapis.com/token', 'services.github.token_url' => 'https://github.com/login/oauth/access_token', 'services.github.api_url' => 'https://api.github.com']);
        (new AppServiceProvider($this->app))->boot();

        $this->app['env'] = 'testing';
        config(['services.github.token_url' => 'https://github.test/token', 'services.github.api_url' => 'https://github.test']);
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
        return ['code' => ['code'], 'seed' => ['seed'], 'redirect' => ['redirect']];
    }

    #[DataProvider('codeMembers')]
    public function test_a_request_without_a_member_is_refused_with_422_and_github_is_not_asked(string $member): void
    {
        $this->standInGitHub();
        $body = $this->githubBody();
        unset($body[$member]);

        $this->api('POST', 'auth/github', $body)->assertStatus(422)->assertExactJson(['error' => 'validation_failed']);
        Http::assertNothingSent();
    }

    public function test_the_seed_is_43_to_128_url_safe_characters_and_nothing_else(): void
    {
        $this->standInGitHub();

        foreach ([str_repeat('s', 42), str_repeat('s', 129), str_repeat('s', 42).'=', str_repeat('s', 42).'+', str_repeat('s', 42).'/', str_repeat('s', 42).' ', str_repeat('s', 42)."\n", str_repeat('s', 42).'é'] as $seed) {
            $this->api('POST', 'auth/github', $this->githubBody(['seed' => $seed]))->assertStatus(422)->assertExactJson(['error' => 'validation_failed']);
        }

        Http::assertNothingSent();

        foreach ([str_repeat('s', 43), str_repeat('-', 43), str_repeat('Z9_', 40)] as $seed) {
            $this->standInGitHub(['seed' => $seed]);
            $this->api('POST', 'auth/github', $this->githubBody(['seed' => $seed]))->assertOk();
        }
    }

    public function test_every_text_field_of_the_github_request_refuses_control_characters(): void
    {
        $this->standInGitHub();

        foreach (['code', 'redirect', 'name'] as $field) {
            $this->api('POST', 'auth/github', $this->githubBody([$field => "text\x01"]))->assertStatus(422);
        }

        Http::assertNothingSent();
    }

    public function test_the_name_of_the_new_mac_is_kept_as_sent_and_is_mac_when_it_is_null_or_left_out(): void
    {
        $this->createGitHubAccount('owner@example.test', '583231');
        $this->standInGitHub();
        $withoutName = $this->githubBody();
        unset($withoutName['name']);

        foreach (["Maria's Mac" => $this->githubBody(['name' => "Maria's Mac"]), 'Mac' => $this->githubBody(['name' => null])] as $expected => $body) {
            $id = $this->api('POST', 'auth/github', $body)->assertOk()->json('challenge');
            $this->assertSame($expected, GoogleChallenge::query()->findOrFail($id)->mac_name);
        }

        $id = $this->api('POST', 'auth/github', $withoutName)->assertOk()->json('challenge');
        $this->assertSame('Mac', GoogleChallenge::query()->findOrFail($id)->mac_name);
    }

    public function test_an_identity_the_client_names_is_ignored(): void
    {
        $this->standInGitHub(['id' => 777, 'emails' => [['email' => 'me@own-domain.example', 'primary' => true, 'verified' => true]]]);
        $named = ['github_id' => 'planted', 'google_sub' => 'planted', 'sub' => 'planted', 'email' => 'planted@example.test', 'authoritative' => true, 'verifier' => str_repeat('v', 43), 'nonce' => 'n'];

        $answer = $this->api('POST', 'auth/github', $this->githubBody($named))->assertOk();

        $this->assertSame('pending', $answer->json('status'));
        $this->assertSame('me@own-domain.example', $answer->json('email'));
        $grant = $this->api('POST', 'auth/register/verify', ['handle' => $answer->json('handle'), 'code' => $this->codeFor('me@own-domain.example')])->json('grant');
        $body = $this->registrationBody($this->secrets('x@example.test'), $grant) + ['github_id' => 'planted', 'google_sub' => 'planted'];
        unset($body['kdf'], $body['auth_key'], $body['password_slot']);
        $this->api('POST', 'auth/register', $body)->assertStatus(201);

        $account = Account::query()->sole();
        $this->assertSame(['777', null], [$account->github_id, $account->google_sub]);
    }

    public function test_the_challenge_of_a_github_account_is_answered_by_another_mac_and_claimed_through_the_github_routes(): void
    {
        $account = $this->createGitHubAccount('owner@example.test', '583231');
        $this->standInGitHub();
        $challenge = $this->api('POST', 'auth/github', $this->githubBody())->assertOk()->json();
        $words = $this->sixWords();
        $poll = ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'appr_auth' => $words['appr_auth']];

        $this->api('POST', 'auth/github/result', $poll)->assertOk()->assertJsonPath('state', 'waiting');
        $this->api('GET', 'auth/approvals', token: $account['token'])->assertOk()->assertJsonPath('approvals.0.id', $challenge['challenge']);
        $this->api('PUT', 'auth/approvals/'.$challenge['challenge'], ['ciphertext' => $this->bytes(73), 'proof_hash' => $words['proof_hash']], $account['token'])->assertOk();

        $this->api('POST', 'auth/github/result', $poll)->assertOk()->assertJsonPath('state', 'approved')->assertJsonPath('account_id', $account['account_id']);
    }

    public function test_the_24_words_open_a_github_challenge_without_an_approval(): void
    {
        $account = $this->createGitHubAccount('owner@example.test', '583231');
        $this->standInGitHub();
        $challenge = $this->api('POST', 'auth/github', $this->githubBody())->assertOk()->json();
        $body = ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret']];

        $this->api('POST', 'auth/github/recover', $body + ['rec_auth' => $this->bytes()])->assertStatus(403)->assertExactJson(['error' => 'invalid_credentials']);
        $this->api('POST', 'auth/github/recover', $body + ['rec_auth' => $account['rec_auth']])->assertOk()->assertJsonPath('account_id', $account['account_id']);
    }

    public function test_a_github_challenge_cannot_be_used_for_an_account_that_no_longer_has_that_identity_and_has_no_google_either(): void
    {
        $account = $this->createAccount('owner@example.test');
        $this->standInGitHub();
        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertOk();
        $challenge = $this->api('POST', 'auth/github', $this->githubBody())->assertOk()->json();
        $words = $this->sixWords();

        // Disconnected behind the service's back: a null google_sub on both sides must not make the challenge theirs.
        DB::table('accounts')->update(['github_id' => null]);

        $this->api('POST', 'auth/github/result', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'appr_auth' => $words['appr_auth']])->assertStatus(403)->assertExactJson(['error' => 'invalid_challenge']);
        $this->api('POST', 'auth/github/recover', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'rec_auth' => $account['rec_auth']])->assertStatus(403)->assertExactJson(['error' => 'invalid_challenge']);
        $this->api('GET', 'auth/approvals', token: $account['token'])->assertOk()->assertJsonPath('approvals', []);
        $this->api('PUT', 'auth/approvals/'.$challenge['challenge'], ['ciphertext' => $this->bytes(73), 'proof_hash' => $words['proof_hash']], $account['token'])->assertStatus(404);
    }
}
