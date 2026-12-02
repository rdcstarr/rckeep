<?php

namespace Tests\Feature;

use App\Models\Account;
use App\Models\VaultItem;
use Illuminate\Support\Str;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * Every UUID at the request boundary is lower-cased, so one account has one id whatever the case it was written in.
 */
class UuidTest extends TestCase
{
    use TalksToTheApi;

    public function test_an_account_id_in_capitals_is_stored_in_lower_case_and_its_slots_open_at_sign_in_and_recovery(): void
    {
        $secrets = $this->secrets('owner@example.test');
        $lower = $secrets['account_id'];
        $secrets['account_id'] = strtoupper($lower);
        $secrets['phrase_item']['id'] = strtoupper($secrets['phrase_item']['id']);
        $grant = $this->grantFor('owner@example.test');

        $created = $this->api('POST', 'auth/register', $this->registrationBody($secrets, $grant))->assertCreated();

        $this->assertSame($lower, $created->json('account_id'));
        $this->assertSame($lower, Account::query()->sole()->id);
        $this->assertSame(strtolower($secrets['phrase_item']['id']), VaultItem::query()->sole()->id);

        $challenge = $this->api('POST', 'auth/login', ['email' => 'owner@example.test', 'auth_key' => $secrets['auth_key']])->json('challenge');
        $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $this->codeFor('owner@example.test')])
            ->assertOk()->assertJson(['account_id' => $lower, 'password_slot' => $secrets['password_slot']]);

        $recover = $this->api('POST', 'auth/recover', ['email' => 'owner@example.test', 'rec_auth' => $secrets['rec_auth']])->json('challenge');
        $this->api('POST', 'auth/recover/verify', ['challenge' => $recover, 'code' => $this->codeFor('owner@example.test')])
            ->assertOk()->assertJson(['account_id' => $lower, 'recovery_slot' => $secrets['recovery_slot']]);
    }

    public function test_the_same_account_id_in_another_case_is_the_same_account_and_cannot_be_registered_twice(): void
    {
        $secrets = $this->secrets('owner@example.test');
        $this->api('POST', 'auth/register', $this->registrationBody($secrets, $this->grantFor('owner@example.test')))->assertCreated();

        $other = $this->secrets('other@example.test');
        $other['account_id'] = strtoupper($secrets['account_id']);
        $this->api('POST', 'auth/register', $this->registrationBody($other, $this->grantFor('other@example.test')))->assertStatus(409);
    }

    public function test_an_item_id_in_capitals_is_the_item_in_lower_case(): void
    {
        $account = $this->createAccount();
        $id = (string) Str::uuid();
        $item = ['kind' => 'storage', 'revision' => 1, 'deleted' => false, 'ciphertext' => $this->bytes(553)];

        $this->api('PUT', 'vault/items/'.strtoupper($id), $item, $account['token'], ['If-None-Match' => '*'])->assertCreated()->assertJsonPath('item.id', $id);
        $this->api('PUT', "vault/items/$id", ['revision' => 2] + $item, $account['token'], ['If-Match' => '1'])->assertOk();
        $this->api('PUT', 'vault/items/'.strtoupper($id), ['revision' => 3] + $item, $account['token'], ['If-Match' => '2'])->assertOk();

        $this->assertContains($id, array_column($this->api('GET', 'vault', token: $account['token'])->json('items'), 'id'));
        $this->assertSame(2, VaultItem::query()->count());
    }

    public function test_an_approval_id_in_capitals_in_the_path_or_a_challenge_in_the_body_works(): void
    {
        $account = $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $this->standInGoogle();
        $challenge = $this->api('POST', 'auth/google', $this->googleBody())->json();
        $words = $this->sixWords();

        $this->api('PUT', 'auth/approvals/'.strtoupper($challenge['challenge']), ['ciphertext' => $this->bytes(73), 'proof_hash' => $words['proof_hash']], $account['token'])->assertOk();
        $this->api('POST', 'auth/google/result', ['challenge' => strtoupper($challenge['challenge']), 'secret' => $challenge['secret'], 'appr_auth' => $words['appr_auth']])
            ->assertOk()->assertJsonPath('state', 'approved');
    }

    public function test_a_path_id_that_is_not_a_uuid_is_not_found_and_a_body_id_that_is_not_one_is_refused(): void
    {
        $account = $this->createAccount();
        $item = ['kind' => 'storage', 'revision' => 1, 'deleted' => false, 'ciphertext' => $this->bytes(553)];

        $this->api('PUT', 'auth/approvals/not-a-uuid', ['ciphertext' => $this->bytes(73), 'proof_hash' => $this->bytes()], $account['token'])->assertStatus(404);
        $this->api('DELETE', 'auth/approvals/12345', token: $account['token'])->assertStatus(404);
        $this->api('PUT', 'vault/items/not-a-uuid', $item, $account['token'], ['If-None-Match' => '*'])->assertStatus(404);

        $secrets = $this->secrets('other@example.test');
        $secrets['account_id'] = 'not-a-uuid';
        $this->api('POST', 'auth/register', $this->registrationBody($secrets, $this->grantFor('other@example.test')))->assertStatus(422);
        $secrets = $this->secrets('other@example.test');
        $secrets['phrase_item']['id'] = 'nope';
        $this->api('POST', 'auth/register', $this->registrationBody($secrets, $this->grantFor('other@example.test')))->assertStatus(422);
        $this->api('POST', 'auth/google/result', ['challenge' => 'x', 'secret' => $this->bytes(), 'appr_auth' => $this->bytes()])->assertStatus(422);
        $this->api('POST', 'auth/google/recover', ['challenge' => 'x', 'secret' => $this->bytes(), 'rec_auth' => $this->bytes()])->assertStatus(422);
    }
}
