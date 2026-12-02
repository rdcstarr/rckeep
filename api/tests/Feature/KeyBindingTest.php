<?php

namespace Tests\Feature;

use App\Exceptions\ApiException;
use App\Models\Account;
use App\Models\Code;
use App\Models\GoogleChallenge;
use App\Services\Approvals;
use App\Support\Secret;
use App\Support\ServerKey;
use Illuminate\Support\Facades\DB;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * Whoever can write to the database but does not hold the server key cannot make one row stand in for another.
 */
class KeyBindingTest extends TestCase
{
    use TalksToTheApi;

    public function test_a_code_moved_to_the_victims_account_opens_nothing(): void
    {
        $attacker = $this->createAccount('attacker@example.test');
        $victim = $this->createAccount('victim@example.test');
        $challenge = $this->api('POST', 'auth/login', ['email' => 'attacker@example.test', 'auth_key' => $attacker['auth_key']])->json('challenge');
        $code = $this->codeFor('attacker@example.test');

        DB::table('codes')->update(['account_id' => $victim['account_id'], 'email' => 'victim@example.test']);

        $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $code])->assertStatus(403)->assertExactJson(['error' => 'invalid_code']);
    }

    public function test_a_code_moved_to_the_victims_account_with_its_own_address_still_opens_nothing(): void
    {
        $attacker = $this->createAccount('attacker@example.test');
        $victim = $this->createAccount('victim@example.test');
        $challenge = $this->api('POST', 'auth/login', ['email' => 'attacker@example.test', 'auth_key' => $attacker['auth_key']])->json('challenge');
        $code = $this->codeFor('attacker@example.test');

        DB::table('codes')->update(['account_id' => $victim['account_id']]);

        $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $code])->assertStatus(403);
    }

    public function test_a_recovery_code_moved_to_the_victims_account_opens_nothing(): void
    {
        $attacker = $this->createAccount('attacker@example.test');
        $victim = $this->createAccount('victim@example.test');
        $challenge = $this->api('POST', 'auth/recover', ['email' => 'attacker@example.test', 'rec_auth' => $attacker['rec_auth']])->json('challenge');
        $code = $this->codeFor('attacker@example.test');

        DB::table('codes')->update(['account_id' => $victim['account_id']]);

        $this->api('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $code])->assertStatus(403);
    }

    public function test_a_password_verifier_copied_to_the_victims_row_does_not_open_the_victim(): void
    {
        $attacker = $this->createAccount('attacker@example.test');
        $this->createAccount('victim@example.test');
        $copied = DB::table('accounts')->where('email', 'attacker@example.test')->value('password_verifier');

        DB::table('accounts')->where('email', 'victim@example.test')->update(['password_verifier' => $copied]);

        $this->api('POST', 'auth/login', ['email' => 'victim@example.test', 'auth_key' => $attacker['auth_key']])->assertStatus(403);
        $this->api('POST', 'auth/login', ['email' => 'attacker@example.test', 'auth_key' => $attacker['auth_key']])->assertOk();
    }

    public function test_a_recovery_verifier_copied_to_the_victims_row_does_not_open_the_victim(): void
    {
        $attacker = $this->createAccount('attacker@example.test');
        $this->createAccount('victim@example.test');
        $copied = DB::table('accounts')->where('email', 'attacker@example.test')->value('recovery_verifier');

        DB::table('accounts')->where('email', 'victim@example.test')->update(['recovery_verifier' => $copied]);

        $this->api('POST', 'auth/recover', ['email' => 'victim@example.test', 'rec_auth' => $attacker['rec_auth']])->assertStatus(403);
    }

    public function test_a_proof_hash_copied_to_another_approval_releases_nothing(): void
    {
        $account = $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $this->standInGoogle();
        $first = $this->api('POST', 'auth/google', $this->googleBody())->json();
        $second = $this->api('POST', 'auth/google', $this->googleBody())->json();
        $words = $this->sixWords();
        $this->api('PUT', 'auth/approvals/'.$first['challenge'], ['ciphertext' => $this->bytes(73), 'proof_hash' => $words['proof_hash']], $account['token'])->assertOk();

        $stored = GoogleChallenge::query()->whereKey($first['challenge'])->sole();
        GoogleChallenge::query()->whereKey($second['challenge'])->update(['state' => 'answered', 'ciphertext' => $stored->ciphertext, 'proof_hash' => $stored->proof_hash]);

        $this->api('POST', 'auth/google/result', ['challenge' => $second['challenge'], 'secret' => $second['secret'], 'appr_auth' => $words['appr_auth']])
            ->assertStatus(200)->assertJsonPath('state', 'waiting');
        $this->api('POST', 'auth/google/result', ['challenge' => $first['challenge'], 'secret' => $first['secret'], 'appr_auth' => $words['appr_auth']])
            ->assertOk()->assertJsonPath('state', 'approved');
    }

    public function test_a_registration_code_copied_to_another_handle_opens_nothing(): void
    {
        $first = $this->startRegistration('owner@example.test');
        $code = $this->codeFor('owner@example.test');
        $second = $this->startRegistration('owner@example.test');

        Code::query()->where('handle_hash', Secret::hash('handle', $second))->delete();
        Code::query()->update(['handle_hash' => Secret::hash('handle', $first)]);

        $this->api('POST', 'auth/register/verify', ['handle' => $second, 'code' => $code])->assertStatus(403);
        $this->assertNotSame($first, $second);
    }

    public function test_a_registration_code_moved_to_another_address_opens_nothing(): void
    {
        $handle = $this->startRegistration('owner@example.test');
        $code = $this->codeFor('owner@example.test');

        DB::table('codes')->update(['email' => 'victim@example.test']);

        $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $code])->assertStatus(403);
    }

    public function test_a_sign_in_code_made_to_live_longer_or_moved_to_another_handle_opens_nothing(): void
    {
        $account = $this->createAccount();
        $challenge = $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->json('challenge');
        $code = $this->codeFor($account['email']);

        DB::table('codes')->where('purpose', 'login')->update(['expires_at' => now()->addYear()]);
        $this->travel(11)->minutes();
        $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $code])->assertStatus(403);
    }

    public function test_a_sign_in_code_moved_to_another_handle_opens_nothing(): void
    {
        $account = $this->createAccount();
        $first = $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->json('challenge');
        $code = $this->codeFor($account['email']);
        $second = $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->json('challenge');
        $firstRow = DB::table('codes')->where('handle_hash', Secret::hash('handle', $first))->first();
        DB::table('codes')->where('handle_hash', Secret::hash('handle', $second))->delete();
        DB::table('codes')->where('id', $firstRow->id)->update(['handle_hash' => Secret::hash('handle', $second)]);

        $this->api('POST', 'auth/login/verify', ['challenge' => $second, 'code' => $code])->assertStatus(403);
    }

    public function test_a_pending_registration_code_moved_to_another_identity_opens_nothing(): void
    {
        $this->standInGoogle(['email' => 'me@own-domain.example', 'sub' => 'real-sub']);
        $handle = $this->api('POST', 'auth/google', $this->googleBody())->json('handle');
        $code = $this->codeFor('me@own-domain.example');

        DB::table('codes')->update(['google_sub' => 'someone-elses-sub']);

        $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $code])->assertStatus(403);
    }

    public function test_handles_grants_and_challenge_secrets_are_stored_as_keyed_hashes_not_plain_ones(): void
    {
        $handle = $this->startRegistration('owner@example.test');
        $grant = $this->grantFor('owner@example.test');
        $this->standInGoogle(['email' => 'owner@gmail.com']);
        $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $challenge = $this->api('POST', 'auth/google', $this->googleBody())->json();

        $this->assertNotContains(hash('sha256', $handle), DB::table('codes')->pluck('handle_hash')->all());
        $this->assertNotContains(hash('sha256', $grant), DB::table('grants')->pluck('secret_hash')->all());
        $this->assertNotContains(hash('sha256', $challenge['secret']), DB::table('google_challenges')->pluck('secret_hash')->all());
        $this->assertContains(Secret::hash('grant', $grant), DB::table('grants')->pluck('secret_hash')->all());
        $this->assertContains(Secret::hash('challenge', $challenge['secret']), DB::table('google_challenges')->pluck('secret_hash')->all());
    }

    public function test_a_grant_row_changed_in_the_database_is_no_longer_a_grant(): void
    {
        $account = $this->createAccount();
        $other = $this->createAccount('other@example.test');
        $body = fn (string $grant) => ['grant' => $grant, 'kdf' => $account['kdf'], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)];
        $reset = function () use ($account) {
            $challenge = $this->api('POST', 'auth/recover', ['email' => $account['email'], 'rec_auth' => $account['rec_auth']])->json('challenge');

            return $this->api('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $this->codeFor($account['email'])])->json('grant');
        };

        foreach ([['account_id' => $other['account_id']], ['expires_at' => now()->addYear()], ['kind' => 'register', 'email' => 'x@example.test']] as $change) {
            DB::table('grants')->delete();
            $grant = $reset();
            DB::table('grants')->update($change);

            $this->api('PUT', 'account/password', $body($grant))->assertStatus(403);
        }

        $this->assertSame($account['auth_key'] !== '', true);
    }

    public function test_a_registration_grant_with_another_address_or_expiry_in_the_database_cannot_create_an_account(): void
    {
        foreach ([['email' => 'victim@example.test'], ['expires_at' => now()->addYear()], ['google_sub' => 'planted']] as $change) {
            DB::table('grants')->delete();
            $grant = $this->grantFor('owner@example.test');
            DB::table('grants')->update($change);

            $this->api('POST', 'auth/register', $this->registrationBody($this->secrets('owner@example.test'), $grant))->assertStatus(403);
        }

        $this->assertSame(0, DB::table('accounts')->count());
    }

    public function test_a_grant_row_written_straight_into_the_database_with_a_plain_hash_cannot_be_used(): void
    {
        $account = $this->createAccount();
        $reset = $this->bytes();
        $register = $this->bytes();
        DB::table('grants')->insert(['kind' => 'reset', 'secret_hash' => hash('sha256', $reset), 'account_id' => $account['account_id'], 'expires_at' => now()->addMinutes(5), 'created_at' => now()]);
        DB::table('grants')->insert(['kind' => 'register', 'secret_hash' => hash('sha256', $register), 'email' => 'planted@example.test', 'expires_at' => now()->addMinutes(5), 'created_at' => now()]);

        $this->api('PUT', 'account/password', ['grant' => $reset, 'kdf' => $account['kdf'], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)])->assertStatus(403);
        $this->api('POST', 'auth/register', $this->registrationBody($this->secrets('planted@example.test'), $register))->assertStatus(403);
    }

    public function test_a_stored_secret_hash_is_the_keyed_hash_computed_independently_for_its_kind(): void
    {
        // A known answer needs a known key, whatever key this run was started with.
        $this->app->instance(ServerKey::class, new ServerKey('dGVzdC1zZXJ2ZXIta2V5LXRlc3Qtc2VydmVyLWtleSE='));

        $this->assertSame('K-OF4O1vEz3cH8U25RuBA_yvgKIucAlRok4XG5XKT8A', Secret::hash('handle', 'abc'));
        $this->assertSame('Gjpyo-ptqrMCtz3l_AqKj1L4V62QD7rv09pZHCVdO-o', Secret::hash('grant', 'abc'));
        $this->assertSame('eoACP0U5QVTHD1Tax4sFQV95GnJSw0CLymKEyriT4Iw', Secret::hash('challenge', 'abc'));
    }

    public function test_a_spent_registration_grant_changed_in_the_database_cannot_repeat_the_registration(): void
    {
        foreach ([['email' => 'someone@example.test'], ['google_sub' => 'planted'], ['expires_at' => now()->addMinutes(20)]] as $change) {
            DB::table('grants')->delete();
            DB::table('accounts')->delete();
            $secrets = $this->secrets('owner@example.test');
            $body = $this->registrationBody($secrets, $this->grantFor('owner@example.test'));
            $this->api('POST', 'auth/register', $body)->assertCreated();

            DB::table('grants')->update($change);

            $this->api('POST', 'auth/register', $body)->assertStatus(403)->assertExactJson(['error' => 'invalid_grant']);
        }
    }

    public function test_a_grant_whose_kind_alone_was_changed_in_the_database_is_not_a_grant_of_the_other_kind(): void
    {
        $account = $this->createAccount();
        $challenge = $this->api('POST', 'auth/recover', ['email' => $account['email'], 'rec_auth' => $account['rec_auth']])->json('challenge');
        $grant = $this->api('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $this->codeFor($account['email'])])->json('grant');

        DB::table('grants')->update(['kind' => 'register']);

        $this->api('POST', 'auth/register', $this->registrationBody($this->secrets('planted@example.test'), $grant))->assertStatus(403)->assertExactJson(['error' => 'invalid_grant']);
        $this->assertSame(1, DB::table('accounts')->count());
    }

    /**
     * Signs in with Google from another Mac and answers the challenge from the account's own.
     *
     * @param  array<string, mixed>  $account  What `createGoogleAccount()` returned
     * @return array<string, mixed> The challenge and its secret, with the proof of its words
     */
    private function answeredChallenge(array $account): array
    {
        $challenge = $this->api('POST', 'auth/google', $this->googleBody())->json();
        $words = $this->sixWords();
        $this->api('PUT', 'auth/approvals/'.$challenge['challenge'], ['ciphertext' => $this->bytes(73), 'proof_hash' => $words['proof_hash']], $account['token'])->assertOk();

        return ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'appr_auth' => $words['appr_auth']];
    }

    public function test_an_answered_challenge_changed_in_the_database_opens_no_account(): void
    {
        $attacker = $this->createGoogleAccount('attacker@gmail.com', 'attacker-sub');
        $victim = $this->createGoogleAccount('victim@gmail.com', 'victim-sub');
        $this->standInGoogle(['sub' => 'attacker-sub', 'email' => 'attacker@gmail.com']);
        $changes = [
            'another account and identity' => ['account_id' => $victim['account_id'], 'google_sub' => 'victim-sub'],
            'another time' => ['expires_at' => now()->addYear()],
            'another secret' => ['secret_hash' => Secret::hash('challenge', 'another-secret')],
        ];

        foreach ($changes as $name => $change) {
            $answered = $this->answeredChallenge($attacker);
            DB::table('google_challenges')->where('id', $answered['challenge'])->update($change);
            $secret = isset($change['secret_hash']) ? ['secret' => 'another-secret'] : [];

            $this->assertSame(403, rescue(fn () => app(Approvals::class)->result($answered['challenge'], $secret['secret'] ?? $answered['secret'], $answered['appr_auth']), fn (ApiException $e) => $e->status, report: false), $name);
        }
    }

    public function test_a_challenge_written_into_the_database_for_another_account_cannot_be_answered_by_it(): void
    {
        $attacker = $this->createGoogleAccount('attacker@gmail.com', 'attacker-sub');
        $victim = $this->createGoogleAccount('victim@gmail.com', 'victim-sub');
        $this->standInGoogle(['sub' => 'attacker-sub', 'email' => 'attacker@gmail.com']);
        $challenge = $this->api('POST', 'auth/google', $this->googleBody())->json('challenge');
        DB::table('google_challenges')->update(['account_id' => $victim['account_id'], 'google_sub' => 'victim-sub']);

        $this->api('PUT', "auth/approvals/$challenge", ['ciphertext' => $this->bytes(73), 'proof_hash' => $this->bytes()], $victim['token'])->assertStatus(404);
        $this->assertNotSame('', $attacker['token']);
    }

    public function test_an_account_registered_in_anothers_place_does_not_open_what_the_other_had(): void
    {
        foreach ([['password_slot'], ['password_slot', 'nonce']] as $index => $planted) {
            $victim = $this->createAccount("victim$index@example.test");
            $row = (array) DB::table('accounts')->where('id', $victim['account_id'])->first();
            DB::table('accounts')->where('id', $victim['account_id'])->delete();
            $attacker = ['account_id' => $victim['account_id']] + $this->secrets("attacker$index@example.test");
            $this->api('POST', 'auth/register', $this->registrationBody($attacker, $this->grantFor($attacker['email'])))->assertCreated();

            DB::table('accounts')->where('id', $victim['account_id'])->update(array_intersect_key($row, array_flip($planted)));

            $login = $this->api('POST', 'auth/login', ['email' => $attacker['email'], 'auth_key' => $attacker['auth_key']]);
            $opened = $login->status() === 200 ? $this->api('POST', 'auth/login/verify', ['challenge' => $login->json('challenge'), 'code' => $this->codeFor($attacker['email'])]) : $login;
            $this->assertNotSame(200, $opened->status(), implode(', ', $planted));
            $this->assertStringNotContainsString($victim['password_slot'], (string) $opened->getContent());
        }
    }

    public function test_a_session_written_or_changed_in_the_database_is_not_a_session(): void
    {
        $attacker = $this->createAccount('attacker@example.test');
        $victim = $this->createAccount('victim@example.test');
        $plain = str_repeat('a', 40);
        $id = DB::table('personal_access_tokens')->insertGetId(['tokenable_type' => Account::class, 'tokenable_id' => $victim['account_id'], 'name' => 'Planted', 'token' => hash('sha256', $plain), 'abilities' => '["*"]', 'created_at' => now(), 'updated_at' => now()]);
        $this->api('GET', 'vault', token: "$id|$plain")->assertStatus(401);

        $this->api('GET', 'vault', token: $attacker['token'])->assertOk();
        DB::table('personal_access_tokens')->where('id', (int) $attacker['token'])->update(['tokenable_id' => $victim['account_id']]);
        $this->api('GET', 'vault', token: $attacker['token'])->assertStatus(401);

        $seal = DB::table('personal_access_tokens')->where('id', (int) $victim['token'])->value('seal');
        DB::table('personal_access_tokens')->where('id', $id)->update(['seal' => $seal]);
        $this->api('GET', 'vault', token: "$id|$plain")->assertStatus(401);
        $this->api('GET', 'vault', token: $victim['token'])->assertOk();
    }

    public function test_what_is_hashed_together_has_one_reading(): void
    {
        $server = app(ServerKey::class);

        $this->assertNotSame($server->macOf('code', ['login', 'a:b', 'c']), $server->macOf('code', ['login', 'a', 'b:c']));
        $this->assertNotSame($server->macOf('code', ['a', '']), $server->macOf('code', ['a', null]));
        $this->assertNotSame($server->macOf('code', ['a', null]), $server->macOf('code', ['a', '-']));
        $this->assertNotSame($server->macOf('code', ['a', 1]), $server->macOf('code', ['a', '1']));
        $this->assertNotSame($server->macOf('code', ['a']), $server->macOf('grant', ['a']));
        $this->assertSame($server->macOf('code', ['a']), $server->macOf('code', ['k' => 'a']));
    }

    /**
     * Deletes an account's row by hand, as somebody who can write to the database, and registers another account with its id.
     *
     * @param  array<string, mixed>  $victim  What `createAccount()` returned
     * @param  string  $email  The address of the one who registers
     * @return array{0: array<string, mixed>, 1: array<string, mixed>} The victim's row as it was, and the account in its place
     */
    private function takeThePlaceOf(array $victim, string $email): array
    {
        $row = (array) DB::table('accounts')->where('id', $victim['account_id'])->first();
        DB::table('accounts')->where('id', $victim['account_id'])->delete();
        $taker = ['account_id' => $victim['account_id']] + $this->secrets($email);
        $taker['token'] = $this->api('POST', 'auth/register', $this->registrationBody($taker, $this->grantFor($email)))->assertCreated()->json('token');

        return [$row, $taker];
    }

    public function test_the_row_of_the_account_whose_place_was_taken_put_back_after_the_code_was_mailed_opens_nothing(): void
    {
        foreach (['login' => ['auth_key', 'password_slot'], 'recover' => ['rec_auth', 'recovery_slot']] as $purpose => [$secret, $slot]) {
            $victim = $this->createAccount("victim-$purpose@example.test");
            [$row, $taker] = $this->takeThePlaceOf($victim, "taker-$purpose@example.test");
            $challenge = $this->api('POST', "auth/$purpose", ['email' => $taker['email'], $secret => $taker[$secret]])->assertOk()->json('challenge');

            DB::table('accounts')->where('id', $victim['account_id'])->update(['nonce' => $row['nonce'], $slot => $row[$slot]]);

            $opened = $this->api('POST', "auth/$purpose/verify", ['challenge' => $challenge, 'code' => $this->codeFor($taker['email'])]);
            $opened->assertStatus(403)->assertExactJson(['error' => 'invalid_code']);
        }
    }

    public function test_a_reset_grant_a_challenge_and_a_session_are_for_the_row_they_were_made_for_and_no_other_with_its_id(): void
    {
        $victim = $this->createAccount('victim@gmail.com');
        [$row, $taker] = $this->takeThePlaceOf($victim, 'taker@gmail.com');
        $challenge = $this->api('POST', 'auth/recover', ['email' => $taker['email'], 'rec_auth' => $taker['rec_auth']])->json('challenge');
        $grant = $this->api('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $this->codeFor($taker['email'])])->assertOk()->json('grant');
        $this->standInGoogle(['sub' => 'taker-sub', 'email' => 'taker@gmail.com']);
        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $taker['auth_key']]), $taker['token'])->assertOk();
        $answered = $this->answeredChallenge($taker);

        // The victim's row as it was, with the taker's identity so that the challenge still finds it.
        DB::table('accounts')->where('id', $victim['account_id'])->update(['google_sub' => 'taker-sub'] + $row);

        $this->api('GET', 'vault', token: $taker['token'])->assertStatus(401);
        $this->api('POST', 'auth/google/result', $answered)->assertStatus(403)->assertExactJson(['error' => 'invalid_challenge']);
        $this->api('PUT', 'account/password', ['grant' => $grant, 'kdf' => $taker['kdf'], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)])
            ->assertStatus(403)->assertExactJson(['error' => 'invalid_grant']);
    }

    public function test_the_sessions_of_a_deleted_row_do_not_open_the_account_registered_in_its_place(): void
    {
        $victim = $this->createAccount('victim@example.test');
        $this->takeThePlaceOf($victim, 'taker@example.test');

        $this->api('GET', 'vault', token: $victim['token'])->assertStatus(401);
    }
}
