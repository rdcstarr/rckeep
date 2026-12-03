<?php

namespace Tests\Feature;

use App\Models\Account;
use App\Models\GoogleChallenge;
use App\Models\Grant;
use App\Services\Grants;
use App\Support\ServerKey;
use Illuminate\Support\Facades\DB;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * What a row moved to another GitHub identity opens, and that Google's rows are sealed as they always were.
 */
class GitHubBindingTest extends TestCase
{
    use TalksToTheApi;

    public function test_a_pending_registration_code_moved_to_another_github_identity_opens_nothing(): void
    {
        $this->standInGitHub(['id' => 777]);
        $handle = $this->api('POST', 'auth/github', $this->githubBody())->json('handle');
        $code = $this->codeFor('octocat@example.test');

        DB::table('codes')->update(['github_id' => 'someone-elses-id']);

        $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $code])->assertStatus(403);
    }

    public function test_a_pending_registration_code_cannot_be_given_a_github_identity_it_had_none_of_or_lose_it(): void
    {
        $this->standInGitHub(['id' => 777]);
        $handle = $this->api('POST', 'auth/github', $this->githubBody())->json('handle');
        $code = $this->codeFor('octocat@example.test');

        DB::table('codes')->update(['github_id' => null]);

        $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $code])->assertStatus(403);
    }

    public function test_a_github_registration_grant_changed_in_the_database_cannot_create_an_account(): void
    {
        foreach ([['github_id' => 'planted'], ['github_id' => null], ['google_sub' => 'planted']] as $change) {
            DB::table('grants')->delete();
            $grant = app(Grants::class)->issue(Grants::REGISTER, ['email' => 'octocat@example.test', 'github_id' => '777']);
            DB::table('grants')->update($change);
            $body = $this->registrationBody($this->secrets('octocat@example.test'), $grant);
            unset($body['kdf'], $body['auth_key'], $body['password_slot']);

            $this->api('POST', 'auth/register', $body)->assertStatus(403);
        }

        $this->assertSame(0, Account::query()->count());
    }

    public function test_a_github_challenge_written_into_the_database_for_another_account_cannot_be_answered_by_it(): void
    {
        $attacker = $this->createGitHubAccount('attacker@example.test', '1');
        $victim = $this->createGitHubAccount('victim@example.test', '2');
        $this->standInGitHub(['id' => 1]);
        $challenge = $this->api('POST', 'auth/github', $this->githubBody())->json('challenge');
        DB::table('google_challenges')->update(['account_id' => $victim['account_id'], 'github_id' => '2']);

        $this->api('PUT', "auth/approvals/$challenge", ['ciphertext' => $this->bytes(73), 'proof_hash' => $this->bytes()], $victim['token'])->assertStatus(404);
        $this->api('PUT', "auth/approvals/$challenge", ['ciphertext' => $this->bytes(73), 'proof_hash' => $this->bytes()], $attacker['token'])->assertStatus(404);
    }

    public function test_a_github_challenge_made_to_look_like_a_google_one_in_the_database_opens_nothing(): void
    {
        $account = $this->createGitHubAccount('octocat@example.test', '583231');
        $this->standInGitHub();
        $challenge = $this->api('POST', 'auth/github', $this->githubBody())->json();

        DB::table('google_challenges')->update(['github_id' => null, 'google_sub' => 'planted']);

        $this->api('POST', 'auth/github/recover', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'rec_auth' => $account['rec_auth']])
            ->assertStatus(403)->assertExactJson(['error' => 'invalid_challenge']);
    }

    public function test_a_google_challenge_and_a_google_grant_are_sealed_as_they_always_were(): void
    {
        $server = app(ServerKey::class);
        $account = $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $this->standInGoogle();
        $challenge = GoogleChallenge::query()->findOrFail($this->api('POST', 'auth/google', $this->googleBody())->json('challenge'));

        // Five fields, with no trace of GitHub: a challenge made before an update, or kept by a rollback, still verifies.
        $this->assertSame(
            $server->macOf('challenge-seal', [$challenge->id, $challenge->secret_hash, Account::query()->findOrFail($account['account_id'])->binding(), 'google-sub-1', $challenge->expires_at->getTimestamp()]),
            $challenge->seal,
        );

        $this->standInGoogle(['sub' => 'new-sub', 'email' => 'new@gmail.com']);
        $this->api('POST', 'auth/google', $this->googleBody())->assertOk();
        $grant = Grant::query()->whereNull('used_at')->sole();
        $this->assertSame(
            $server->macOf('grant-seal', ['register', $grant->secret_hash, null, null, 'new-sub', 'new@gmail.com', $grant->expires_at->getTimestamp()]),
            $grant->seal,
        );
    }
}
