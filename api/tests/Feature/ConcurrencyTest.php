<?php

namespace Tests\Feature;

use App\Models\Account;
use App\Models\GoogleChallenge;
use App\Models\VaultItem;
use Illuminate\Support\Str;
use Tests\Concerns\TalksToTheApi;
use Tests\ConcurrentTestCase;
use Tests\Support\Race;

/**
 * Races that must have one winner, run in separate processes against PostgreSQL.
 */
class ConcurrencyTest extends ConcurrentTestCase
{
    use TalksToTheApi;

    /**
     * Reduces what a race returned to its statuses, sorted.
     *
     * @param  list<mixed>  $answers  What `Race::run()` returned
     * @return list<int> The statuses in ascending order
     */
    private function statuses(array $answers): array
    {
        $statuses = array_map(fn ($answer) => is_array($answer) ? $answer[0] : $answer, $answers);
        sort($statuses);

        return $statuses;
    }

    public function test_the_same_registration_sent_twice_at_once_creates_one_account_and_both_are_answered(): void
    {
        $secrets = $this->secrets('owner@example.test');
        $body = $this->registrationBody($secrets, $this->grantFor('owner@example.test'));

        $answers = Race::run([
            fn () => $this->api('POST', 'auth/register', $body)->getStatusCode(),
            fn () => $this->api('POST', 'auth/register', $body)->getStatusCode(),
        ]);

        $this->assertSame([201, 201], $answers);
        $this->assertSame(1, Account::query()->count());
        $this->assertSame(1, VaultItem::query()->count());
    }

    public function test_one_grant_used_for_two_different_accounts_at_once_creates_exactly_one(): void
    {
        $grant = $this->grantFor('owner@example.test');
        $jobs = array_map(fn (int $i) => fn () => $this->api('POST', 'auth/register', $this->registrationBody($this->secrets('owner@example.test'), $grant))->getStatusCode(), range(1, 5));

        $answers = Race::run($jobs);

        $this->assertSame([201, 403, 403, 403, 403], $this->statuses($answers));
        $this->assertSame(1, Account::query()->count());
    }

    public function test_two_grants_for_one_address_create_one_account_and_refuse_the_other(): void
    {
        $first = $this->grantFor('owner@example.test');
        $second = $this->grantFor('owner@example.test');

        $answers = Race::run([
            fn () => $this->api('POST', 'auth/register', $this->registrationBody($this->secrets('owner@example.test'), $first))->getStatusCode(),
            fn () => $this->api('POST', 'auth/register', $this->registrationBody($this->secrets('owner@example.test'), $second))->getStatusCode(),
        ]);

        $this->assertSame([201, 409], $this->statuses($answers));
        $this->assertSame(1, Account::query()->count());
    }

    public function test_one_mailed_code_used_by_many_at_once_works_for_exactly_one(): void
    {
        $handle = $this->startRegistration('owner@example.test');
        $code = $this->codeFor('owner@example.test');

        $answers = Race::run(array_map(fn () => fn () => $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $code])->getStatusCode(), range(1, 6)));

        $this->assertSame([200, 403, 403, 403, 403, 403], $this->statuses($answers));
    }

    public function test_one_sign_in_code_used_by_many_at_once_opens_exactly_one_session(): void
    {
        $account = $this->createAccount();
        $challenge = $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $account['auth_key']])->json('challenge');
        $code = $this->codeFor('owner@example.test');

        $answers = Race::run(array_map(fn () => fn () => $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $code])->getStatusCode(), range(1, 6)));

        // The code is spent by the first; the rest are refused, and the limit across challenges may refuse the last of them.
        $statuses = $this->statuses($answers);
        $this->assertSame(1, count(array_keys($statuses, 200, true)));
        $this->assertSame([], array_diff(array_slice($statuses, 1), [403, 429]));
    }

    public function test_one_recovery_grant_used_by_many_at_once_changes_the_password_once(): void
    {
        $account = $this->createAccount();
        $challenge = $this->api('POST', 'auth/recover', ['email' => 'owner@example.test', 'rec_auth' => $account['rec_auth']])->json('challenge');
        $grant = $this->api('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $this->codeFor('owner@example.test')])->json('grant');

        $answers = Race::run(array_map(fn () => fn () => $this->api('PUT', 'account/password', [
            'grant' => $grant, 'kdf' => ['m' => 262144, 't' => 3, 'p' => 4], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73),
        ])->getStatusCode(), range(1, 5)));

        $this->assertSame([200, 403, 403, 403, 403], $this->statuses($answers));
    }

    public function test_two_sessions_changing_the_password_at_once_one_wins_and_the_other_is_signed_out(): void
    {
        $account = $this->createAccount();
        $second = $this->signIn($account);
        $change = fn (string $token) => fn () => $this->api('PUT', 'account/password', [
            'current_auth_key' => $account['auth_key'], 'kdf' => ['m' => 262144, 't' => 3, 'p' => 4], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73),
        ], $token)->getStatusCode();

        $answers = Race::run([$change($account['token']), $change($second)]);

        $this->assertSame([200, 401], $this->statuses($answers));
    }

    public function test_two_signed_in_macs_answering_one_approval_at_once_the_first_counts(): void
    {
        $account = $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $second = Account::query()->sole()->startSession('Second Mac');
        $this->standInGoogle();
        $challenge = $this->api('POST', 'auth/google', $this->googleBody())->json();
        $answer = fn (string $token) => fn () => $this->api('PUT', 'auth/approvals/'.$challenge['challenge'], ['ciphertext' => $this->bytes(73), 'proof_hash' => $this->bytes()], $token)->getStatusCode();

        $answers = Race::run([$answer($account['token']), $answer($second)]);

        $this->assertSame([200, 409], $this->statuses($answers));
        $this->assertSame('answered', GoogleChallenge::query()->sole()->state);
    }

    public function test_an_answer_and_a_denial_at_once_the_first_counts(): void
    {
        $account = $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $second = Account::query()->sole()->startSession('Second Mac');
        $this->standInGoogle();
        $challenge = $this->api('POST', 'auth/google', $this->googleBody())->json();

        $answers = Race::run([
            fn () => $this->api('PUT', 'auth/approvals/'.$challenge['challenge'], ['ciphertext' => $this->bytes(73), 'proof_hash' => $this->bytes()], $account['token'])->getStatusCode(),
            fn () => $this->api('DELETE', 'auth/approvals/'.$challenge['challenge'], token: $second)->getStatusCode(),
        ]);

        $this->assertSame([200, 409], $this->statuses($answers));
    }

    public function test_the_right_proof_sent_by_many_at_once_releases_the_approval_exactly_once(): void
    {
        $account = $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $this->standInGoogle();
        $challenge = $this->api('POST', 'auth/google', $this->googleBody())->json();
        $words = $this->sixWords();
        $this->api('PUT', 'auth/approvals/'.$challenge['challenge'], ['ciphertext' => $this->bytes(73), 'proof_hash' => $words['proof_hash']], $account['token'])->assertOk();

        $answers = Race::run(array_map(fn () => fn () => $this->api('POST', 'auth/google/result', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'appr_auth' => $words['appr_auth']])->getStatusCode(), range(1, 5)));

        $this->assertSame([200, 403, 403, 403, 403], $this->statuses($answers));
        $this->assertNull(GoogleChallenge::query()->where('ended_reason', 'taken')->sole()->ciphertext);
    }

    public function test_the_24_words_used_by_many_at_once_open_the_challenge_exactly_once(): void
    {
        $account = $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $this->standInGoogle();
        $challenge = $this->api('POST', 'auth/google', $this->googleBody())->json();

        $answers = Race::run(array_map(fn () => fn () => $this->api('POST', 'auth/google/recover', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'rec_auth' => $account['rec_auth']])->getStatusCode(), range(1, 5)));

        $this->assertSame([200, 403, 403, 403, 403], $this->statuses($answers));
    }

    public function test_two_storages_created_at_once_only_one_stays_live(): void
    {
        $account = $this->createAccount();
        $create = fn () => fn () => $this->api('PUT', 'vault/items/'.Str::uuid(), ['kind' => 'storage', 'revision' => 1, 'deleted' => false, 'ciphertext' => $this->bytes(553)], $account['token'], ['If-None-Match' => '*'])->getStatusCode();

        $answers = Race::run([$create(), $create(), $create()]);

        $this->assertSame([201, 409, 409], $this->statuses($answers));
        $this->assertSame(1, VaultItem::query()->where('kind', 'storage')->where('deleted', false)->count());
    }

    public function test_two_creates_of_the_same_item_at_once_one_is_kept_and_the_other_gets_the_current(): void
    {
        $account = $this->createAccount();
        $id = (string) Str::uuid();
        $create = fn () => fn () => $this->api('PUT', "vault/items/$id", ['kind' => 'storage', 'revision' => 1, 'deleted' => false, 'ciphertext' => $this->bytes(553)], $account['token'], ['If-None-Match' => '*'])->getStatusCode();

        $answers = Race::run([$create(), $create()]);

        $this->assertSame([201, 412], $this->statuses($answers));
    }

    public function test_many_macs_saving_from_the_same_revision_at_once_only_the_first_is_kept(): void
    {
        $account = $this->createAccount();
        $id = (string) Str::uuid();
        $this->api('PUT', "vault/items/$id", ['kind' => 'storage', 'revision' => 1, 'deleted' => false, 'ciphertext' => $this->bytes(553)], $account['token'], ['If-None-Match' => '*'])->assertCreated();

        $answers = Race::run(array_map(fn (int $i) => fn () => $this->api('PUT', "vault/items/$id", ['kind' => 'storage', 'revision' => 1 + $i, 'deleted' => false, 'ciphertext' => $this->bytes(553)], $account['token'], ['If-Match' => '1'])->getStatusCode(), range(1, 6)));

        $this->assertSame([200, 412, 412, 412, 412, 412], $this->statuses($answers));
    }
}
