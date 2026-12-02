<?php

namespace Tests\Feature;

use App\Models\Account;
use App\Services\GoogleIdentity;
use Illuminate\Support\Facades\Http;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * Connecting and disconnecting Google in Settings, and setting a password on an account without one.
 */
class GoogleSettingsTest extends TestCase
{
    use TalksToTheApi;

    public function test_connecting_with_the_right_password_makes_that_google_account_sign_in_to_this_account(): void
    {
        $account = $this->createAccount('owner@example.test');
        $this->standInGoogle(['sub' => 'my-google', 'email' => 'whoever@gmail.com']);

        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $account['auth_key']]), $account['token'])
            ->assertOk()->assertExactJson(['status' => 'connected']);

        $this->assertSame('my-google', Account::query()->sole()->google_sub);
        $this->api('POST', 'auth/google', $this->googleBody())->assertOk()->assertJsonPath('status', 'challenge');
    }

    public function test_connecting_with_a_wrong_password_changes_nothing_and_does_not_call_google(): void
    {
        $account = $this->createAccount();
        $this->standInGoogle();

        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $this->bytes()]), $account['token'])
            ->assertStatus(403)->assertExactJson(['error' => 'invalid_credentials']);

        $this->assertNull(Account::query()->sole()->google_sub);
        Http::assertNothingSent();
    }

    public function test_a_code_asked_for_at_another_server_connects_nothing(): void
    {
        $account = $this->createAccount();
        $this->standInGoogle(['nonce' => GoogleIdentity::nonce('https://evil.example', 'nonce-1')]);

        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $account['auth_key']]), $account['token'])
            ->assertStatus(403)->assertExactJson(['error' => 'google_token_invalid']);

        $this->assertNull(Account::query()->sole()->google_sub);
    }

    public function test_a_google_account_already_used_by_another_account_is_refused_and_nothing_changes(): void
    {
        $this->createGoogleAccount('first@example.test', 'google-sub-1');
        $mine = $this->createAccount('mine@example.test');
        $this->standInGoogle(['sub' => 'google-sub-1']);

        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $mine['auth_key']]), $mine['token'])
            ->assertStatus(409)->assertExactJson(['error' => 'google_in_use']);

        $this->assertNull(Account::query()->where('email', 'mine@example.test')->sole()->google_sub);
    }

    public function test_an_account_connects_only_one_google_account(): void
    {
        $account = $this->createAccount();
        $this->standInGoogle(['sub' => 'one']);
        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertOk();
        $this->standInGoogle(['sub' => 'two']);

        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $account['auth_key']]), $account['token'])
            ->assertStatus(409)->assertExactJson(['error' => 'google_connected']);

        $this->assertSame('one', Account::query()->sole()->google_sub);
    }

    public function test_the_identity_named_by_the_mac_when_connecting_is_ignored_and_only_the_redeemed_one_counts(): void
    {
        $account = $this->createAccount();
        $this->standInGoogle(['sub' => 'redeemed']);

        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $account['auth_key'], 'google_sub' => 'named-by-the-mac', 'sub' => 'also-named']), $account['token'])->assertOk();

        $this->assertSame('redeemed', Account::query()->sole()->google_sub);
    }

    public function test_connecting_needs_a_session_and_a_redeemable_code(): void
    {
        $account = $this->createAccount();
        $this->standInGoogle();
        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $account['auth_key']]))->assertStatus(401);

        $this->standInGoogle(status: 400);
        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertStatus(403)->assertExactJson(['error' => 'google_refused']);
        $this->assertNull(Account::query()->sole()->google_sub);
    }

    public function test_disconnecting_with_the_right_password_ends_google_sign_in(): void
    {
        $account = $this->createAccount('owner@gmail.com');
        $this->standInGoogle();
        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertOk();

        $this->api('DELETE', 'account/google', ['current_auth_key' => $this->bytes()], $account['token'])->assertStatus(403);
        $this->api('DELETE', 'account/google', ['current_auth_key' => $account['auth_key']], $account['token'])->assertOk()->assertExactJson(['status' => 'disconnected']);

        $this->assertNull(Account::query()->sole()->google_sub);
        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403)->assertExactJson(['error' => 'address_has_account']);
    }

    public function test_disconnecting_when_nothing_is_connected_says_so(): void
    {
        $account = $this->createAccount();

        $this->api('DELETE', 'account/google', ['current_auth_key' => $account['auth_key']], $account['token'])->assertStatus(409)->assertExactJson(['error' => 'google_not_connected']);
    }

    public function test_an_account_without_a_password_refuses_to_connect_or_disconnect_as_a_wrong_password_would(): void
    {
        $account = $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $this->standInGoogle(['sub' => 'another']);

        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $this->bytes()]), $account['token'])
            ->assertStatus(403)->assertExactJson(['error' => 'invalid_credentials']);
        $this->api('DELETE', 'account/google', ['current_auth_key' => $this->bytes()], $account['token'])
            ->assertStatus(403)->assertExactJson(['error' => 'invalid_credentials']);

        $this->assertSame('google-sub-1', Account::query()->sole()->google_sub);
    }

    public function test_an_account_without_a_password_sets_one_with_the_24_words_the_code_and_a_new_key_and_other_macs_sign_in_again(): void
    {
        $account = $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $other = Account::query()->sole()->startSession('Other Mac');

        $challenge = $this->api('POST', 'auth/recover', ['email' => 'owner@gmail.com', 'rec_auth' => $account['rec_auth']])->assertOk()->json('challenge');
        $grant = $this->api('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $this->codeFor('owner@gmail.com')])->assertOk()->json('grant');
        $body = ['grant' => $grant, 'kdf' => ['m' => 262144, 't' => 3, 'p' => 4], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)];

        $new = $this->api('PUT', 'account/password', $body)->assertOk()->json('token');

        $this->api('GET', 'vault', token: $new)->assertOk();
        $this->api('GET', 'vault', token: $other)->assertStatus(401);
        $this->api('GET', 'vault', token: $account['token'])->assertStatus(401);
        $this->api('POST', 'auth/login', ['email' => 'owner@gmail.com', 'auth_key' => $body['auth_key']])->assertOk();
        $this->api('POST', 'auth/params', ['email' => 'owner@gmail.com'])->assertExactJson(['kdf' => $body['kdf']]);
        $this->assertNotNull(Account::query()->sole()->password_verifier);
    }

    public function test_the_wrapped_keys_of_the_account_are_never_in_a_google_answer(): void
    {
        $account = $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $this->standInGoogle();

        $answer = $this->api('POST', 'auth/google', $this->googleBody())->getContent();

        $this->assertStringNotContainsString($account['recovery_slot'], $answer);
        $this->assertStringNotContainsString($account['phrase_item']['ciphertext'], $answer);
    }

    public function test_connecting_or_disconnecting_without_the_current_password_key_is_refused_with_422(): void
    {
        $account = $this->createAccount('owner@gmail.com');
        $this->standInGoogle();

        $this->api('PUT', 'account/google', $this->googleBody(), $account['token'])->assertStatus(422)->assertExactJson(['error' => 'validation_failed']);
        $this->api('DELETE', 'account/google', [], $account['token'])->assertStatus(422)->assertExactJson(['error' => 'validation_failed']);
    }
}
