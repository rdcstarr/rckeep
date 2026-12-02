<?php

namespace Tests\Feature;

use App\Mail\CodeMail;
use App\Models\Account;
use App\Models\Code;
use App\Models\Grant;
use App\Models\VaultItem;
use App\Services\Grants;
use App\Support\B64;
use App\Support\ServerKey;
use Illuminate\Database\Events\QueryExecuted;
use Illuminate\Database\Events\TransactionCommitted;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Event;
use Illuminate\Support\Facades\Mail;
use Illuminate\Support\Str;
use PHPUnit\Framework\Attributes\DataProvider;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * Creating an account: who may, the mailed code, the grant and the account.
 */
class RegistrationTest extends TestCase
{
    use TalksToTheApi;

    public function test_phase_1_closed_registration_gives_an_unlisted_address_the_usual_answer_and_no_mail(): void
    {
        config(['rckeep.registration.open' => false, 'rckeep.registration.emails' => ['owner@example.test']]);

        $listed = $this->api('POST', 'auth/register/start', ['email' => 'owner@example.test'])->assertOk()->json();
        $unlisted = $this->api('POST', 'auth/register/start', ['email' => 'stranger@example.test'])->assertOk()->json();

        $this->assertSame(array_keys($listed), array_keys($unlisted));
        $this->assertNotSame($listed['handle'], $unlisted['handle']);
        Mail::assertSent(CodeMail::class, 1);
        Mail::assertNotSent(CodeMail::class, fn (CodeMail $m) => $m->hasTo('stranger@example.test'));
        $this->assertSame(0, Account::query()->count());
        // One real code, and one for the address that may not register, which nobody was sent.
        $this->assertSame(2, Code::query()->count());
    }

    public function test_closed_registration_refuses_a_code_asked_for_while_it_was_open(): void
    {
        config(['rckeep.registration.open' => true]);
        $handle = $this->startRegistration('late@example.test');
        $code = $this->codeFor('late@example.test');
        config(['rckeep.registration.open' => false]);

        $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $code])->assertStatus(403)->assertExactJson(['error' => 'invalid_code']);
    }

    public function test_a_listed_address_gives_the_code_it_received_and_its_account_can_be_created(): void
    {
        config(['rckeep.registration.open' => false, 'rckeep.registration.emails' => ['owner@example.test']]);

        $secrets = $this->secrets('owner@example.test');
        $grant = $this->grantFor('owner@example.test');

        $this->api('POST', 'auth/register', $this->registrationBody($secrets, $grant))->assertCreated()->assertJsonStructure(['account_id', 'token']);
        $this->assertSame('owner@example.test', Account::query()->sole()->email);
    }

    public function test_the_listed_addresses_are_read_from_the_environment_trimmed_and_lower_case(): void
    {
        $set = function (string $name, string $value): void {
            $_ENV[$name] = $_SERVER[$name] = $value;
            putenv("$name=$value");
        };

        $set('REGISTRATION_EMAILS', ' Owner@Example.test ,second@example.test,, ');
        $set('REGISTRATION_OPEN', 'false');
        $closed = require config_path('rckeep.php');
        $set('REGISTRATION_OPEN', 'true');
        $open = require config_path('rckeep.php');
        $set('REGISTRATION_EMAILS', '');

        $this->assertSame(['owner@example.test', 'second@example.test'], $closed['registration']['emails']);
        $this->assertFalse($closed['registration']['open']);
        $this->assertTrue($open['registration']['open']);
    }

    public function test_the_answer_is_a_handle_and_the_same_shape_for_a_new_an_existing_and_an_unlisted_address(): void
    {
        $this->createAccount('taken@example.test');
        config(['rckeep.registration.open' => false, 'rckeep.registration.emails' => ['new@example.test']]);

        foreach (['new@example.test', 'taken@example.test', 'unlisted@example.test'] as $email) {
            $answer = $this->api('POST', 'auth/register/start', ['email' => $email])->assertOk();

            $this->assertSame(['handle'], array_keys($answer->json()));
            $this->assertSame(32, strlen((string) B64::decode($answer->json('handle'))));
        }
    }

    public function test_the_address_that_already_has_an_account_gets_no_mail(): void
    {
        $this->createAccount('taken@example.test');
        Mail::fake();

        $this->api('POST', 'auth/register/start', ['email' => 'taken@example.test'])->assertOk();

        Mail::assertNothingSent();
    }

    public function test_a_stranger_registering_an_existing_address_again_and_again_does_not_delay_its_owners_codes(): void
    {
        $account = $this->createAccount('taken@example.test');

        foreach (range(1, 8) as $ignored) {
            $this->api('POST', 'auth/register/start', ['email' => 'taken@example.test']);
        }

        $challenge = $this->api('POST', 'auth/login', ['email' => 'taken@example.test', 'auth_key' => $account['auth_key']])->assertOk()->json('challenge');
        $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $this->codeFor('taken@example.test')])->assertOk();

        $recover = $this->api('POST', 'auth/recover', ['email' => 'taken@example.test', 'rec_auth' => $account['rec_auth']])->assertOk();
        $this->assertNotEmpty($recover->json('challenge'));
    }

    public function test_the_sixth_registration_request_in_an_hour_is_refused_for_every_address_alike(): void
    {
        $this->createAccount('taken@example.test');

        // The account's own creation already asked once for `taken`.
        foreach (['new@example.test' => 5, 'taken@example.test' => 4] as $email => $allowed) {
            foreach (range(1, $allowed) as $ignored) {
                $this->api('POST', 'auth/register/start', ['email' => $email])->assertOk();
            }

            $this->api('POST', 'auth/register/start', ['email' => $email])->assertStatus(429)->assertHeader('Retry-After');
        }
    }

    public function test_the_request_that_created_an_account_sent_again_succeeds_without_creating_anything_or_a_new_code(): void
    {
        $secrets = $this->secrets('owner@example.test');
        $grant = $this->grantFor('owner@example.test');
        $body = $this->registrationBody($secrets, $grant);

        $first = $this->api('POST', 'auth/register', $body)->assertCreated();
        $again = $this->api('POST', 'auth/register', $body)->assertCreated();

        $this->assertSame($first->json('account_id'), $again->json('account_id'));
        $this->assertSame(1, Account::query()->count());
        $this->assertSame(1, VaultItem::query()->count());
        Mail::assertSent(CodeMail::class, 1);
    }

    /**
     * Lists every condition of a repeated registration, each to be broken alone.
     *
     * @return array<string, array{0: string}> The condition that is broken
     */
    public static function repeatConditions(): array
    {
        return [
            'another grant' => ['grant'], 'another account id' => ['account_id'], 'another password key' => ['auth_key'],
            'another recovery key' => ['rec_auth'], 'after the grant expired' => ['expiry'], 'nothing changed' => ['none'],
        ];
    }

    #[DataProvider('repeatConditions')]
    public function test_a_repeated_registration_is_accepted_only_when_every_condition_holds_and_each_one_alone_refuses_it(string $broken): void
    {
        $secrets = $this->secrets('owner@example.test');
        $grant = $this->grantFor('owner@example.test');
        $spare = $this->grantFor('spare@example.test');
        $this->api('POST', 'auth/register', $this->registrationBody($secrets, $grant))->assertCreated();
        $repeat = $this->registrationBody($secrets, $grant);

        match ($broken) {
            'grant' => $repeat['grant'] = $spare,
            'account_id' => $repeat['account_id'] = (string) Str::uuid(),
            'auth_key' => $repeat['auth_key'] = $this->bytes(),
            'rec_auth' => $repeat['rec_auth'] = $this->bytes(),
            'expiry' => $this->travel(31)->minutes(),
            'none' => null,
        };

        $answer = $this->api('POST', 'auth/register', $repeat);

        $broken === 'none' ? $answer->assertCreated() : $this->assertContains($answer->getStatusCode(), [403, 409]);
        $this->assertSame(1, Account::query()->where('email', 'owner@example.test')->count());
    }

    #[DataProvider('repeatConditions')]
    public function test_a_repeated_google_registration_is_accepted_only_when_every_condition_holds(string $broken): void
    {
        $secrets = $this->secrets('owner@example.test');
        $grant = app(Grants::class)->issue(Grants::REGISTER, ['email' => 'owner@example.test', 'google_sub' => 'sub']);
        $spare = app(Grants::class)->issue(Grants::REGISTER, ['email' => 'spare@example.test', 'google_sub' => 'sub2']);
        $body = $this->registrationBody($secrets, $grant);
        unset($body['kdf'], $body['auth_key'], $body['password_slot']);
        $this->api('POST', 'auth/register', $body)->assertCreated();
        $repeat = $body;

        match ($broken) {
            'grant' => $repeat['grant'] = $spare,
            'account_id' => $repeat['account_id'] = (string) Str::uuid(),
            'auth_key' => $repeat += ['auth_key' => $this->bytes(), 'kdf' => $secrets['kdf'], 'password_slot' => $this->bytes(73)],
            'rec_auth' => $repeat['rec_auth'] = $this->bytes(),
            'expiry' => $this->travel(31)->minutes(),
            'none' => null,
        };

        $answer = $this->api('POST', 'auth/register', $repeat);

        $broken === 'none' ? $answer->assertCreated() : $this->assertContains($answer->getStatusCode(), [403, 409, 422]);
    }

    public function test_a_spent_grant_of_another_account_cannot_repeat_the_registration_of_this_one(): void
    {
        $mine = $this->secrets('mine@example.test');
        $this->api('POST', 'auth/register', $this->registrationBody($mine, $this->grantFor('mine@example.test')))->assertCreated();
        $yours = $this->secrets('yours@example.test');
        $yoursGrant = $this->grantFor('yours@example.test');
        $this->api('POST', 'auth/register', $this->registrationBody($yours, $yoursGrant))->assertCreated();

        // Every key and the account id are mine; only the spent grant is somebody else's.
        $this->api('POST', 'auth/register', $this->registrationBody($mine, $yoursGrant))->assertStatus(403)->assertExactJson(['error' => 'invalid_grant']);
    }

    public function test_a_registration_without_a_password_cannot_repeat_the_registration_of_an_account_that_has_one(): void
    {
        $secrets = $this->secrets('owner@example.test');
        $grant = $this->grantFor('owner@example.test');
        $this->api('POST', 'auth/register', $this->registrationBody($secrets, $grant))->assertCreated();
        $body = $this->registrationBody($secrets, $grant);
        unset($body['kdf'], $body['auth_key'], $body['password_slot']);

        $this->api('POST', 'auth/register', $body)->assertStatus(403)->assertExactJson(['error' => 'invalid_grant']);
    }

    public function test_a_repeated_registration_leaves_the_transaction_that_holds_the_accounts_table_before_it_locks_the_account(): void
    {
        $secrets = $this->secrets('owner@example.test');
        $body = $this->registrationBody($secrets, $this->grantFor('owner@example.test'));
        $this->api('POST', 'auth/register', $body)->assertCreated();
        $log = [];
        Event::listen(QueryExecuted::class, function (QueryExecuted $query) use (&$log) {
            $log[] = preg_replace('/\s+/', ' ', $query->sql);
        });
        Event::listen(TransactionCommitted::class, function () use (&$log) {
            $log[] = 'COMMIT';
        });

        $this->api('POST', 'auth/register', $body)->assertCreated();

        $table = $this->positionOf($log, 'lock table accounts in row exclusive mode');
        $commit = $this->positionOf($log, 'COMMIT');
        $row = $this->positionOf($log, 'from "accounts" where "accounts"."id" = ? limit 1 for update');
        $this->assertNotNull($table);
        $this->assertLessThan($commit, $table, 'the table was not locked first');
        $this->assertLessThan($row, $commit, 'the account was locked inside the transaction that holds the table');
    }

    /**
     * Finds where a statement was run in a log.
     *
     * @param  list<string>  $log  The statements and commits, in order
     * @param  string  $needle  A part of the statement, in lower case
     * @return int|null The position of the first that contains it
     */
    private function positionOf(array $log, string $needle): ?int
    {
        foreach ($log as $position => $entry) {
            if (str_contains(strtolower($entry), strtolower($needle))) {
                return $position;
            }
        }

        return null;
    }

    public function test_the_same_grant_with_another_verifier_is_refused(): void
    {
        $secrets = $this->secrets('owner@example.test');
        $grant = $this->grantFor('owner@example.test');
        $this->api('POST', 'auth/register', $this->registrationBody($secrets, $grant))->assertCreated();

        $other = ['auth_key' => $this->bytes()] + $this->registrationBody($secrets, $grant);
        $this->api('POST', 'auth/register', $other)->assertStatus(403)->assertExactJson(['error' => 'invalid_grant']);

        $stolen = ['account_id' => (string) Str::uuid()] + $this->registrationBody($secrets, $grant);
        $this->api('POST', 'auth/register', $stolen)->assertStatus(403);
    }

    public function test_a_grant_is_good_for_thirty_minutes(): void
    {
        $secrets = $this->secrets('owner@example.test');
        $grant = $this->grantFor('owner@example.test');

        $this->travel(31)->minutes();

        $this->api('POST', 'auth/register', $this->registrationBody($secrets, $grant))->assertStatus(403)->assertExactJson(['error' => 'invalid_grant']);
        $this->assertSame(0, Account::query()->count());
    }

    public function test_a_made_up_grant_is_refused(): void
    {
        $this->api('POST', 'auth/register', $this->registrationBody($this->secrets('owner@example.test'), $this->bytes()))->assertStatus(403);
    }

    public function test_identity_named_by_the_client_is_ignored_and_only_the_grants_counts(): void
    {
        $secrets = $this->secrets('owner@example.test');
        $grant = $this->grantFor('owner@example.test');
        $body = $this->registrationBody($secrets, $grant) + ['email' => 'victim@example.test', 'google_sub' => 'victims-google'];

        $this->api('POST', 'auth/register', $body)->assertCreated();

        $account = Account::query()->sole();
        $this->assertSame('owner@example.test', $account->email);
        $this->assertNull($account->google_sub);
    }

    public function test_the_account_the_grant_holds_a_google_identity_for_takes_it_from_the_grant(): void
    {
        $secrets = $this->secrets('owner@example.test');
        $grant = app(Grants::class)->issue(Grants::REGISTER, ['email' => 'owner@example.test', 'google_sub' => 'sub-from-grant']);
        $body = $this->registrationBody($secrets, $grant);
        unset($body['kdf'], $body['auth_key'], $body['password_slot']);

        $this->api('POST', 'auth/register', $body + ['google_sub' => 'sub-from-client'])->assertCreated();

        $account = Account::query()->sole();
        $this->assertSame('sub-from-grant', $account->google_sub);
        $this->assertNull($account->password_verifier);
    }

    public function test_a_grant_that_holds_a_google_identity_cannot_carry_a_password_and_a_plain_one_must(): void
    {
        $secrets = $this->secrets('owner@example.test');
        $google = app(Grants::class)->issue(Grants::REGISTER, ['email' => 'owner@example.test', 'google_sub' => 'sub']);
        $this->api('POST', 'auth/register', $this->registrationBody($secrets, $google))->assertStatus(422);

        $plain = $this->grantFor('other@example.test');
        $body = $this->registrationBody($this->secrets('other@example.test'), $plain);
        unset($body['kdf'], $body['auth_key'], $body['password_slot']);
        $this->api('POST', 'auth/register', $body)->assertStatus(422);

        $this->assertSame(0, Account::query()->count());
    }

    public function test_key_derivation_parameters_other_than_the_servers_are_refused(): void
    {
        $secrets = $this->secrets('owner@example.test');
        $secrets['kdf']['m'] = 1024;

        $this->api('POST', 'auth/register', $this->registrationBody($secrets, $this->grantFor('owner@example.test')))->assertStatus(422);
    }

    public function test_the_account_and_its_phrase_item_are_made_together_or_not_at_all(): void
    {
        VaultItem::creating(fn () => throw new \RuntimeException('disk full'));
        $secrets = $this->secrets('owner@example.test');
        $grant = $this->grantFor('owner@example.test');

        $this->api('POST', 'auth/register', $this->registrationBody($secrets, $grant))->assertStatus(500);

        $this->assertSame(0, Account::query()->count());
        $this->assertNull(Grant::query()->where('kind', 'register')->sole()->used_at);
    }

    public function test_the_wrapped_keys_and_verifiers_rest_encrypted_and_hashed(): void
    {
        $secrets = $this->createAccount();
        $row = (array) DB::table('accounts')->first();
        $server = app(ServerKey::class);

        $this->assertStringNotContainsString($secrets['auth_key'], json_encode($row));
        $this->assertStringNotContainsString($secrets['rec_auth'], json_encode($row));
        $this->assertStringNotContainsString($secrets['password_slot'], json_encode($row));
        $this->assertStringNotContainsString($secrets['recovery_slot'], json_encode($row));
        $this->assertSame($secrets['password_slot'], $server->open($row['password_slot'], "slot:{$row['id']}.{$row['nonce']}:password"));
        $this->assertSame($secrets['recovery_slot'], $server->open($row['recovery_slot'], "slot:{$row['id']}.{$row['nonce']}:recovery"));
    }

    public function test_codes_rest_as_keyed_hashes(): void
    {
        $this->api('POST', 'auth/register/start', ['email' => 'owner@example.test'])->assertOk();
        $code = $this->codeFor('owner@example.test');

        $this->assertMatchesRegularExpression('/^\d{8}$/', $code);
        $this->assertStringNotContainsString($code, json_encode(DB::table('codes')->get()));
    }

    public function test_a_database_leak_without_the_servers_configuration_holds_nothing_to_guess_against(): void
    {
        $secrets = $this->createAccount();
        $dump = json_encode([
            DB::table('accounts')->get(), DB::table('codes')->get(), DB::table('grants')->get(), DB::table('google_challenges')->get(),
            DB::table('personal_access_tokens')->get(), DB::table('vault_items')->get(), DB::table('cache')->get(),
        ]);

        foreach (['auth_key', 'rec_auth', 'password_slot', 'recovery_slot', 'token'] as $secret) {
            $this->assertStringNotContainsString($secrets[$secret], $dump);
            $this->assertStringNotContainsString((string) Str::after($secrets[$secret], '|'), $dump);
        }
    }

    public function test_a_wrong_code_five_times_kills_it_and_the_right_digits_are_refused_too(): void
    {
        $handle = $this->startRegistration('owner@example.test');
        $code = $this->codeFor('owner@example.test');
        $wrong = $code === '00000000' ? '11111111' : '00000000';

        foreach (range(1, 5) as $ignored) {
            $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $wrong])->assertStatus(403);
        }

        $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $code])->assertStatus(403)->assertExactJson(['error' => 'invalid_code']);
    }

    public function test_a_code_works_once_and_for_ten_minutes(): void
    {
        $handle = $this->startRegistration('owner@example.test');
        $code = $this->codeFor('owner@example.test');

        $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $code])->assertOk();
        $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $code])->assertStatus(403);

        $late = $this->startRegistration('late@example.test');
        $lateCode = $this->codeFor('late@example.test');
        $this->travel(11)->minutes();
        $this->api('POST', 'auth/register/verify', ['handle' => $late, 'code' => $lateCode])->assertStatus(403);
    }

    public function test_asking_again_does_not_end_a_code_already_sent(): void
    {
        $first = $this->startRegistration('owner@example.test');
        $firstCode = $this->codeFor('owner@example.test');
        $this->startRegistration('owner@example.test');

        $this->api('POST', 'auth/register/verify', ['handle' => $first, 'code' => $firstCode])->assertOk();
    }

    public function test_a_code_for_another_handle_or_purpose_is_refused(): void
    {
        $handle = $this->startRegistration('owner@example.test');
        $code = $this->codeFor('owner@example.test');
        $other = $this->startRegistration('other@example.test');

        $this->api('POST', 'auth/register/verify', ['handle' => $other, 'code' => $code])->assertStatus(403);

        $account = $this->createAccount('taken@example.test');
        $challenge = $this->api('POST', 'auth/login', ['email' => 'taken@example.test', 'auth_key' => $account['auth_key']])->json('challenge');
        $loginCode = $this->codeFor('taken@example.test');
        $this->api('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $loginCode])->assertStatus(403);
        $this->api('POST', 'auth/register/verify', ['handle' => $challenge, 'code' => $loginCode])->assertStatus(403);
        $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $code])->assertOk();
    }

    public function test_more_than_five_codes_for_one_address_and_purpose_in_an_hour_are_refused_with_the_time_to_wait(): void
    {
        $account = $this->createAccount('taken@example.test');

        foreach (range(1, 5) as $ignored) {
            $this->api('POST', 'auth/login', ['email' => 'taken@example.test', 'auth_key' => $account['auth_key']])->assertOk();
        }

        Mail::fake();
        $this->api('POST', 'auth/login', ['email' => 'taken@example.test', 'auth_key' => $account['auth_key']])->assertStatus(429)->assertHeader('Retry-After');
        Mail::assertNothingSent();

        $this->api('POST', 'auth/recover', ['email' => 'taken@example.test', 'rec_auth' => $account['rec_auth']])->assertOk();
    }

    public function test_expired_codes_are_deleted_when_the_next_one_is_made(): void
    {
        $this->api('POST', 'auth/register/start', ['email' => 'old@example.test'])->assertOk();
        $this->travel(11)->minutes();
        $this->api('POST', 'auth/register/start', ['email' => 'new@example.test'])->assertOk();

        $this->assertSame(['new@example.test'], Code::query()->pluck('email')->all());
    }

    public function test_a_code_is_mailed_to_the_address_it_was_asked_for(): void
    {
        $this->api('POST', 'auth/register/start', ['email' => 'owner@example.test'])->assertOk();

        Mail::assertSent(CodeMail::class, fn (CodeMail $mail): bool => $mail->hasTo('owner@example.test'));
    }

    public function test_the_first_session_carries_the_name_the_mac_gave_and_mac_when_it_gave_none_also_when_the_request_is_repeated(): void
    {
        foreach ([['named@example.test', 'First Mac'], ['unnamed@example.test', null]] as [$email, $name]) {
            $body = ['name' => $name] + $this->registrationBody($this->secrets($email), $this->grantFor($email));
            $expected = $name ?? 'Mac';

            $first = $this->api('POST', 'auth/register', $body)->assertCreated()->json('token');
            $again = $this->api('POST', 'auth/register', $body)->assertCreated()->json('token');

            $this->assertSame($expected, $this->sessionName($first));
            $this->assertSame($expected, $this->sessionName($again));
        }
    }
}
