<?php

namespace Tests\Feature;

use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * The key-derivation cost, the same for every address.
 */
class ParamsTest extends TestCase
{
    use TalksToTheApi;

    public function test_every_address_gets_the_one_cost_and_nothing_else(): void
    {
        $this->createAccount();
        $this->createGoogleAccount('google@example.test');

        foreach (['OWNER@example.test ', 'google@example.test', 'nobody@example.test'] as $email) {
            $this->api('POST', 'auth/params', ['email' => $email])->assertOk()->assertExactJson(['kdf' => ['m' => 262144, 't' => 3, 'p' => 4]]);
        }
    }

    public function test_the_answer_for_an_address_never_changes(): void
    {
        $ask = fn (): string => $this->api('POST', 'auth/params', ['email' => 'owner@example.test'])->assertOk()->getContent();
        $before = $ask();

        $account = $this->createAccount();
        $this->assertSame($before, $ask());

        $this->api('PUT', 'account/password', [
            'current_auth_key' => $account['auth_key'], 'kdf' => $account['kdf'], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73),
        ], $account['token'])->assertOk();
        $this->assertSame($before, $ask());

        $this->assertSame(0, $this->artisan('account:delete', ['email' => 'owner@example.test', '--force' => true]));
        $this->assertSame($before, $ask());
    }

    public function test_a_salt_is_not_taken_from_anybody(): void
    {
        $secrets = $this->secrets('owner@example.test');
        $secrets['kdf']['salt'] = $this->bytes(16);

        $this->api('POST', 'auth/register', $this->registrationBody($secrets, $this->grantFor('owner@example.test')))->assertStatus(422);
    }

    public function test_a_known_and_an_unknown_email_cost_the_same_hashing_work(): void
    {
        $this->createAccount();
        $key = $this->countHashing();

        $this->api('POST', 'auth/params', ['email' => 'owner@example.test'])->assertOk();
        $known = $key->macs;

        $key->macs = 0;
        $this->api('POST', 'auth/params', ['email' => 'nobody@example.test'])->assertOk();

        $this->assertSame($known, $key->macs);
    }

    public function test_a_malformed_email_is_refused_without_echoing_it(): void
    {
        $this->api('POST', 'auth/params', ['email' => 'not an email'])->assertStatus(422)->assertExactJson(['error' => 'validation_failed']);
    }

    public function test_one_address_asking_again_and_again_is_told_how_long_to_wait(): void
    {
        $limit = config('rckeep.throttle.address.max');

        foreach (range(1, $limit) as $i) {
            $this->api('POST', 'auth/params', ['email' => "n$i@example.test"])->assertOk();
        }

        $this->api('POST', 'auth/params', ['email' => 'late@example.test'])
            ->assertStatus(429)
            ->assertExactJson(['error' => 'too_many_attempts'])
            ->assertHeader('Retry-After');
    }
}
