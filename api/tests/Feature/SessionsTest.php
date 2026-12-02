<?php

namespace Tests\Feature;

use App\Models\Account;
use Illuminate\Support\Facades\Artisan;
use Illuminate\Support\Facades\DB;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * Ending sessions and deleting accounts.
 */
class SessionsTest extends TestCase
{
    use TalksToTheApi;

    public function test_log_out_ends_only_this_session(): void
    {
        $account = $this->createAccount();
        $other = $this->signIn($account);

        $this->api('POST', 'auth/logout', token: $account['token'])->assertOk();

        $this->api('GET', 'vault', token: $account['token'])->assertStatus(401)->assertExactJson(['error' => 'unauthenticated']);
        $this->api('GET', 'vault', token: $other)->assertOk();
    }

    public function test_log_out_other_macs_ends_every_other_session_and_keeps_this_one(): void
    {
        $account = $this->createAccount();
        $second = $this->signIn($account, 'Second');
        $third = $this->signIn($account, 'Third');

        $this->api('POST', 'auth/logout-others', token: $second)->assertOk();

        $this->api('GET', 'vault', token: $second)->assertOk();
        $this->api('GET', 'vault', token: $account['token'])->assertStatus(401);
        $this->api('GET', 'vault', token: $third)->assertStatus(401);
    }

    public function test_log_out_other_macs_leaves_other_accounts_alone(): void
    {
        $mine = $this->createAccount('mine@example.test');
        $yours = $this->createAccount('yours@example.test');

        $this->api('POST', 'auth/logout-others', token: $mine['token'])->assertOk();

        $this->api('GET', 'vault', token: $yours['token'])->assertOk();
    }

    public function test_log_out_other_macs_leaves_a_code_that_waits_which_proves_more_than_a_session(): void
    {
        $account = $this->createAccount();
        $challenge = $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->json('challenge');
        $code = $this->codeFor($account['email']);

        $this->api('POST', 'auth/logout-others', token: $account['token'])->assertOk();

        $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $code])->assertOk();
    }

    public function test_a_request_without_a_session_or_with_a_made_up_one_is_refused_alike(): void
    {
        $this->api('GET', 'vault')->assertStatus(401)->assertExactJson(['error' => 'unauthenticated']);
        $this->api('GET', 'vault', token: '1|'.$this->bytes())->assertStatus(401)->assertExactJson(['error' => 'unauthenticated']);
        $this->api('POST', 'auth/logout')->assertStatus(401);
    }

    public function test_the_operator_deletes_an_account_and_nothing_of_it_is_left_and_its_sessions_are_refused(): void
    {
        $account = $this->createAccount();
        $second = $this->signIn($account);
        $this->api('POST', 'auth/recover', ['email' => $account['email'], 'rec_auth' => $account['rec_auth']])->assertOk();
        $keep = $this->createAccount('keep@example.test');

        $this->assertSame(0, $this->artisan('account:delete', ['email' => 'OWNER@example.test', '--force' => true]));

        $this->assertSame(['keep@example.test'], Account::query()->pluck('email')->all());
        $this->api('GET', 'vault', token: $account['token'])->assertStatus(401);
        $this->api('GET', 'vault', token: $second)->assertStatus(401);
        $this->api('GET', 'vault', token: $keep['token'])->assertOk();

        foreach (['codes', 'grants', 'google_challenges', 'vault_items', 'personal_access_tokens'] as $table) {
            $column = in_array($table, ['personal_access_tokens'], true) ? 'tokenable_id' : 'account_id';
            $this->assertSame(0, DB::table($table)->where($column, $account['account_id'])->count(), $table);
        }
        $this->assertSame(0, DB::table('codes')->where('email', 'owner@example.test')->count());
    }

    public function test_deleting_an_unknown_account_says_so(): void
    {
        $this->assertSame(1, $this->artisan('account:delete', ['email' => 'nobody@example.test', '--force' => true]));
    }

    public function test_the_operator_ends_the_sessions_of_one_account(): void
    {
        $mine = $this->createAccount('mine@example.test');
        $yours = $this->createAccount('yours@example.test');

        $this->assertSame(0, $this->artisan('account:end-sessions', ['email' => 'mine@example.test']));

        $this->api('GET', 'vault', token: $mine['token'])->assertStatus(401);
        $this->api('GET', 'vault', token: $yours['token'])->assertOk();
    }

    public function test_the_operator_ends_every_session_and_open_attempt_of_every_account(): void
    {
        $mine = $this->createAccount('mine@example.test');
        $yours = $this->createAccount('yours@example.test');
        $grant = $this->grantFor('new@example.test');
        $challenge = $this->api('POST', 'auth/login', ['email' => 'mine@example.test', 'auth_key' => $mine['auth_key']])->json('challenge');
        $code = $this->codeFor('mine@example.test');

        $this->assertSame(0, $this->artisan('account:end-sessions'));

        $this->api('GET', 'vault', token: $mine['token'])->assertStatus(401);
        $this->api('GET', 'vault', token: $yours['token'])->assertStatus(401);
        $this->api('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $code])->assertStatus(403);
        $this->api('POST', 'auth/register', $this->registrationBody($this->secrets('new@example.test'), $grant))->assertStatus(403);
        $this->assertSame(2, Account::query()->count());
    }

    public function test_ending_the_sessions_of_an_unknown_account_says_so(): void
    {
        $this->assertSame(1, $this->artisan('account:end-sessions', ['email' => 'nobody@example.test']));
    }

    /**
     * Runs a console command without asking anything and reads what it said.
     *
     * @param  string  $command  The command's name
     * @param  array<string, mixed>  $arguments  Its arguments and options
     * @return array{0: int, 1: string} The exit code and the output
     */
    private function console(string $command, array $arguments = []): array
    {
        $code = Artisan::call($command, $arguments + ['--no-interaction' => true]);

        return [$code, trim(Artisan::output())];
    }

    public function test_the_operator_is_told_when_no_account_has_the_address_it_named(): void
    {
        $this->assertSame([1, 'No account has that address.'], $this->console('account:delete', ['email' => 'nobody@example.test', '--force' => true]));
        $this->assertSame([1, 'No account has that address.'], $this->console('account:end-sessions', ['email' => 'nobody@example.test']));
    }

    public function test_the_operator_is_told_what_was_done(): void
    {
        $account = $this->createAccount();
        $this->createAccount('other@example.test');

        $this->assertSame([0, 'Ended.'], $this->console('account:end-sessions', ['email' => $account['email']]));
        $this->assertSame([0, 'Every session and open attempt ended.'], $this->console('account:end-sessions'));
        $this->assertSame([0, 'Deleted.'], $this->console('account:delete', ['email' => $account['email'], '--force' => true]));
    }

    public function test_deleting_an_account_without_the_go_ahead_changes_nothing(): void
    {
        $account = $this->createAccount();

        [$code] = $this->console('account:delete', ['email' => $account['email']]);

        $this->assertSame(1, $code);
        $this->assertSame(1, Account::query()->count());
        $this->api('GET', 'vault', token: $account['token'])->assertOk();
    }
}
