<?php

namespace Tests\Feature;

use App\Models\Account;
use App\Models\GoogleChallenge;
use Illuminate\Database\QueryException;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Http;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * Connecting and disconnecting GitHub in Settings, and what ends it elsewhere.
 */
class GitHubSettingsTest extends TestCase
{
    use TalksToTheApi;

    /**
     * Makes an account with a password that has both Google and GitHub connected.
     *
     * @return array<string, mixed> The secrets and the session's `token`
     */
    private function accountWithBoth(): array
    {
        $account = $this->createAccount('owner@example.test');
        $this->standInGoogle(['sub' => 'google-sub-1']);
        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertOk();
        $this->standInGitHub(['id' => 583231]);
        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertOk();

        return $account;
    }

    /**
     * Opens one challenge at each provider for the account that has both.
     *
     * @return array{google: array<string, mixed>, github: array<string, mixed>} The two challenges with their secrets
     */
    private function bothChallenges(): array
    {
        $this->standInGoogle(['sub' => 'google-sub-1']);
        $google = $this->api('POST', 'auth/google', $this->googleBody())->assertOk()->json();
        $this->standInGitHub(['id' => 583231]);
        $github = $this->api('POST', 'auth/github', $this->githubBody())->assertOk()->json();

        return ['google' => $google, 'github' => $github];
    }

    /**
     * Asks what became of a challenge, as the new Mac does.
     *
     * @param  string  $provider  `google` or `github`
     * @param  array<string, mixed>  $challenge  What the sign-in answered with
     * @return string The state the answer gives, or the error when it is refused
     */
    private function stateOf(string $provider, array $challenge): string
    {
        $answer = $this->api('POST', "auth/$provider/result", ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'appr_auth' => $this->sixWords()['appr_auth']]);

        return (string) ($answer->json('state') ?? $answer->json('error'));
    }

    public function test_connecting_with_the_right_password_makes_that_github_account_sign_in_to_this_account(): void
    {
        $account = $this->createAccount('owner@example.test');
        $this->standInGitHub(['id' => 4242, 'emails' => [['email' => 'whoever@example.test', 'primary' => true, 'verified' => true]]]);

        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $account['auth_key']]), $account['token'])
            ->assertOk()->assertExactJson(['status' => 'connected']);

        $this->assertSame('4242', Account::query()->sole()->github_id);
        $this->api('POST', 'auth/github', $this->githubBody())->assertOk()->assertJsonPath('status', 'challenge');
    }

    public function test_connecting_with_a_wrong_password_changes_nothing_and_does_not_call_github(): void
    {
        $account = $this->createAccount();
        $this->standInGitHub();

        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $this->bytes()]), $account['token'])
            ->assertStatus(403)->assertExactJson(['error' => 'invalid_credentials']);

        $this->assertNull(Account::query()->sole()->github_id);
        Http::assertNothingSent();
    }

    public function test_a_code_asked_for_at_another_server_connects_nothing(): void
    {
        $account = $this->createAccount();
        $this->standInGitHub(['origin' => 'https://evil.example']);

        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $account['auth_key']]), $account['token'])
            ->assertStatus(403)->assertExactJson(['error' => 'github_refused']);

        $this->assertNull(Account::query()->sole()->github_id);
    }

    public function test_an_account_without_a_primary_verified_address_connects_nothing(): void
    {
        $account = $this->createAccount();
        $this->standInGitHub(['emails' => []]);

        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $account['auth_key']]), $account['token'])
            ->assertStatus(403)->assertExactJson(['error' => 'github_no_email']);

        $this->assertNull(Account::query()->sole()->github_id);
    }

    public function test_a_github_account_already_used_by_another_account_is_refused_and_nothing_changes_and_the_token_is_still_revoked(): void
    {
        $this->createGitHubAccount('first@example.test', '583231');
        $mine = $this->createAccount('mine@example.test');
        $this->standInGitHub(['id' => 583231]);

        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $mine['auth_key']]), $mine['token'])
            ->assertStatus(409)->assertExactJson(['error' => 'github_in_use']);

        $this->assertNull(Account::query()->where('email', 'mine@example.test')->sole()->github_id);
        Http::assertSent(fn ($request) => $request->method() === 'DELETE');
    }

    public function test_a_github_identifier_that_is_somebodys_google_subject_is_not_in_use(): void
    {
        $this->createGoogleAccount('first@example.test', '583231');
        $mine = $this->createAccount('mine@example.test');
        $this->standInGitHub(['id' => 583231]);

        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $mine['auth_key']]), $mine['token'])->assertOk();
    }

    public function test_an_account_connects_only_one_github_account(): void
    {
        $account = $this->createAccount();
        $this->standInGitHub(['id' => 1]);
        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertOk();
        $this->standInGitHub(['id' => 2]);

        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $account['auth_key']]), $account['token'])
            ->assertStatus(409)->assertExactJson(['error' => 'github_connected']);

        $this->assertSame('1', Account::query()->sole()->github_id);
        Http::assertSent(fn ($request) => $request->method() === 'DELETE');
    }

    public function test_the_identity_named_by_the_mac_when_connecting_is_ignored_and_only_the_redeemed_one_counts(): void
    {
        $account = $this->createAccount();
        $this->standInGitHub(['id' => 4242]);

        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $account['auth_key'], 'github_id' => 'named-by-the-mac', 'google_sub' => 'named-too', 'sub' => 'also-named']), $account['token'])->assertOk();

        $account = Account::query()->sole();
        $this->assertSame('4242', $account->github_id);
        $this->assertNull($account->google_sub);
    }

    public function test_connecting_needs_a_session_and_a_redeemable_code(): void
    {
        $account = $this->createAccount();
        $this->standInGitHub();
        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $account['auth_key']]))->assertStatus(401);

        $this->standInGitHub(['token' => Http::response(['error' => 'bad_verification_code'])]);
        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertStatus(403)->assertExactJson(['error' => 'github_refused']);
        $this->assertNull(Account::query()->sole()->github_id);
    }

    public function test_disconnecting_with_the_right_password_ends_github_sign_in(): void
    {
        $account = $this->createAccount('octocat@example.test');
        $this->standInGitHub();
        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertOk();

        $this->api('DELETE', 'account/github', ['current_auth_key' => $this->bytes()], $account['token'])->assertStatus(403);
        $this->api('DELETE', 'account/github', ['current_auth_key' => $account['auth_key']], $account['token'])->assertOk()->assertExactJson(['status' => 'disconnected']);

        $this->assertNull(Account::query()->sole()->github_id);
        $this->api('POST', 'auth/github', $this->githubBody())->assertOk()->assertJsonPath('status', 'pending');
    }

    public function test_disconnecting_when_nothing_is_connected_says_so(): void
    {
        $account = $this->createAccount();

        $this->api('DELETE', 'account/github', ['current_auth_key' => $account['auth_key']], $account['token'])->assertStatus(409)->assertExactJson(['error' => 'github_not_connected']);
    }

    public function test_an_account_with_only_google_has_no_github_to_disconnect_and_the_reverse(): void
    {
        $google = $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $github = $this->createGitHubAccount('octocat@example.test', '583231');

        $this->api('DELETE', 'account/github', ['current_auth_key' => $this->bytes()], $google['token'])->assertStatus(403);
        $this->api('DELETE', 'account/google', ['current_auth_key' => $this->bytes()], $github['token'])->assertStatus(403);
        $this->assertSame(['google-sub-1', null], [Account::query()->where('email', 'owner@gmail.com')->sole()->google_sub, Account::query()->where('email', 'owner@gmail.com')->sole()->github_id]);
    }

    public function test_an_account_without_a_password_refuses_to_connect_or_disconnect_as_a_wrong_password_would(): void
    {
        $account = $this->createGitHubAccount('octocat@example.test', '583231');
        $this->standInGitHub(['id' => 999]);

        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $this->bytes()]), $account['token'])
            ->assertStatus(403)->assertExactJson(['error' => 'invalid_credentials']);
        $this->api('DELETE', 'account/github', ['current_auth_key' => $this->bytes()], $account['token'])
            ->assertStatus(403)->assertExactJson(['error' => 'invalid_credentials']);

        $this->assertSame('583231', Account::query()->sole()->github_id);
    }

    public function test_an_account_without_a_password_sets_one_with_the_24_words_and_keeps_its_github(): void
    {
        $account = $this->createGitHubAccount('octocat@example.test', '583231');
        $other = Account::query()->sole()->startSession('Other Mac');

        $challenge = $this->api('POST', 'auth/recover', ['email' => 'octocat@example.test', 'rec_auth' => $account['rec_auth']])->assertOk()->json('challenge');
        $grant = $this->api('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $this->codeFor('octocat@example.test')])->assertOk()->json('grant');
        $body = ['grant' => $grant, 'kdf' => ['m' => 262144, 't' => 3, 'p' => 4], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)];

        $new = $this->api('PUT', 'account/password', $body)->assertOk()->json('token');

        $this->api('GET', 'vault', token: $new)->assertOk()->assertJsonPath('account.github', true);
        $this->api('GET', 'vault', token: $other)->assertStatus(401);
        $this->assertSame('583231', Account::query()->sole()->github_id);
        $this->assertNotNull(Account::query()->sole()->password_verifier);
    }

    public function test_the_wrapped_keys_of_the_account_are_never_in_a_github_answer(): void
    {
        $account = $this->createGitHubAccount('octocat@example.test', '583231');
        $this->standInGitHub();

        $answer = $this->api('POST', 'auth/github', $this->githubBody())->getContent();

        $this->assertStringNotContainsString($account['recovery_slot'], $answer);
        $this->assertStringNotContainsString($account['phrase_item']['ciphertext'], $answer);
    }

    public function test_connecting_or_disconnecting_without_the_current_password_key_is_refused_with_422(): void
    {
        $account = $this->createAccount('octocat@example.test');
        $this->standInGitHub();

        $this->api('PUT', 'account/github', $this->githubBody(), $account['token'])->assertStatus(422)->assertExactJson(['error' => 'validation_failed']);
        $this->api('DELETE', 'account/github', [], $account['token'])->assertStatus(422)->assertExactJson(['error' => 'validation_failed']);
    }

    public function test_the_vault_says_which_of_the_two_are_connected(): void
    {
        $account = $this->createAccount('owner@example.test');
        $this->api('GET', 'vault', token: $account['token'])->assertJsonPath('account.google', false)->assertJsonPath('account.github', false);

        $this->standInGitHub();
        $this->api('PUT', 'account/github', $this->githubBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertOk();

        $this->api('GET', 'vault', token: $account['token'])->assertJsonPath('account.google', false)->assertJsonPath('account.github', true);
    }

    public function test_disconnecting_github_ends_only_github_challenges_while_a_google_one_of_the_same_account_goes_on(): void
    {
        $account = $this->accountWithBoth();
        $challenges = $this->bothChallenges();

        $this->api('DELETE', 'account/github', ['current_auth_key' => $account['auth_key']], $account['token'])->assertOk();

        $this->assertSame('waiting', $this->stateOf('google', $challenges['google']));
        $this->assertSame('invalid_challenge', $this->stateOf('github', $challenges['github']));
        $this->assertSame([null], GoogleChallenge::query()->pluck('github_id')->all());
        $this->api('GET', 'auth/approvals', token: $account['token'])->assertOk()->assertJsonCount(1, 'approvals')->assertJsonPath('approvals.0.id', $challenges['google']['challenge']);
    }

    public function test_disconnecting_google_ends_only_google_challenges_while_a_github_one_of_the_same_account_goes_on(): void
    {
        $account = $this->accountWithBoth();
        $challenges = $this->bothChallenges();

        $this->api('DELETE', 'account/google', ['current_auth_key' => $account['auth_key']], $account['token'])->assertOk();

        $this->assertSame('waiting', $this->stateOf('github', $challenges['github']));
        $this->assertSame('invalid_challenge', $this->stateOf('google', $challenges['google']));
        $this->api('GET', 'auth/approvals', token: $account['token'])->assertOk()->assertJsonCount(1, 'approvals')->assertJsonPath('approvals.0.id', $challenges['github']['challenge']);
    }

    public function test_an_approval_of_a_github_challenge_that_waits_is_ended_when_github_is_disconnected_and_releases_nothing(): void
    {
        $account = $this->accountWithBoth();
        $challenges = $this->bothChallenges();
        $words = $this->sixWords();
        $this->api('PUT', 'auth/approvals/'.$challenges['github']['challenge'], ['ciphertext' => $this->bytes(73), 'proof_hash' => $words['proof_hash']], $account['token'])->assertOk();

        $this->api('DELETE', 'account/github', ['current_auth_key' => $account['auth_key']], $account['token'])->assertOk();

        $this->api('POST', 'auth/github/result', ['challenge' => $challenges['github']['challenge'], 'secret' => $challenges['github']['secret'], 'appr_auth' => $words['appr_auth']])
            ->assertStatus(403)->assertExactJson(['error' => 'invalid_challenge']);
    }

    public function test_logging_out_the_other_macs_ends_the_challenges_of_both_providers(): void
    {
        $account = $this->accountWithBoth();
        $this->bothChallenges();
        $session = Account::query()->sole()->startSession('Third Mac');

        $this->api('POST', 'auth/logout-others', token: $session)->assertOk();

        $this->assertSame(0, GoogleChallenge::query()->count());
    }

    public function test_a_password_change_disconnects_both_and_ends_the_challenges_of_both(): void
    {
        $account = $this->accountWithBoth();
        $this->bothChallenges();
        $body = ['current_auth_key' => $account['auth_key'], 'kdf' => $account['kdf'], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)];

        $this->api('PUT', 'account/password', $body, $account['token'])->assertOk();

        $row = Account::query()->sole();
        $this->assertSame([null, null], [$row->google_sub, $row->github_id]);
        $this->assertSame(0, GoogleChallenge::query()->count());
    }

    public function test_a_password_reset_disconnects_both(): void
    {
        $account = $this->accountWithBoth();
        $challenge = $this->api('POST', 'auth/recover', ['email' => 'owner@example.test', 'rec_auth' => $account['rec_auth']])->assertOk()->json('challenge');
        $grant = $this->api('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $this->codeFor('owner@example.test')])->assertOk()->json('grant');

        $this->api('PUT', 'account/password', ['grant' => $grant, 'kdf' => $account['kdf'], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)])->assertOk();

        $row = Account::query()->sole();
        $this->assertSame([null, null], [$row->google_sub, $row->github_id]);
    }

    public function test_a_github_only_account_without_a_way_in_cannot_exist_in_the_database(): void
    {
        $account = $this->createGitHubAccount('octocat@example.test', '583231');

        $this->expectException(QueryException::class);

        DB::table('accounts')->where('id', $account['account_id'])->update(['github_id' => null]);
    }
}
