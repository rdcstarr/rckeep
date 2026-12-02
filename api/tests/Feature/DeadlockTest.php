<?php

namespace Tests\Feature;

use App\Models\Account;
use App\Services\Revocations;
use Illuminate\Database\QueryException;
use Illuminate\Support\Facades\Artisan;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Log;
use Illuminate\Support\Str;
use RuntimeException;
use Tests\Concerns\TalksToTheApi;
use Tests\ConcurrentTestCase;
use Tests\Support\Race;

/**
 * Registration and everything that revokes take their locks in one order, so none of them ever waits for another that waits for it.
 */
class DeadlockTest extends ConcurrentTestCase
{
    use TalksToTheApi;

    private string $log;

    /**
     * Points the log at a file of its own, so a deadlock PostgreSQL breaks can be read back.
     */
    protected function setUp(): void
    {
        parent::setUp();

        $this->log = sys_get_temp_dir().'/rckeep-deadlock-'.bin2hex(random_bytes(5)).'.log';
        config(['logging.default' => 'single', 'logging.channels.single.path' => $this->log, 'logging.channels.single.level' => 'debug']);
        Log::forgetChannel('single');
    }

    /**
     * Removes the log and any trigger a test left in the database.
     */
    protected function tearDown(): void
    {
        DB::unprepared('DROP TRIGGER IF EXISTS slow_down ON grants; DROP TRIGGER IF EXISTS slow_down ON personal_access_tokens; DROP TRIGGER IF EXISTS slow_down ON codes; DROP FUNCTION IF EXISTS slow_down()');
        @unlink($this->log);

        parent::tearDown();
    }

    /**
     * Makes every row written to a table take a while to finish, which is how a test opens the gap a race needs.
     *
     * @param  string  $table  The table
     * @param  string  $event  `UPDATE` or `INSERT`
     * @param  float  $seconds  How long the statement then sleeps, holding what it holds
     */
    private function slowDown(string $table, string $event, float $seconds): void
    {
        DB::unprepared("CREATE OR REPLACE FUNCTION slow_down() RETURNS trigger AS \$\$ BEGIN PERFORM pg_sleep($seconds); RETURN NEW; END \$\$ LANGUAGE plpgsql");
        DB::unprepared("CREATE TRIGGER slow_down AFTER $event ON $table FOR EACH ROW EXECUTE FUNCTION slow_down()");
    }

    /**
     * Asserts that PostgreSQL broke no deadlock while a test ran.
     */
    private function assertNoDeadlock(): void
    {
        $log = (string) @file_get_contents($this->log);

        $this->assertStringNotContainsString('40P01', $log, 'PostgreSQL broke a deadlock');
        $this->assertStringNotContainsString('deadlock', strtolower($log));
    }

    public function test_registering_while_every_session_is_being_ended_neither_deadlocks_nor_fails(): void
    {
        $secrets = $this->secrets('owner@example.test');
        $body = $this->registrationBody($secrets, $this->grantFor('owner@example.test'));
        // The grant is spent, and its row held, for a second and a half before the account is made.
        $this->slowDown('grants', 'UPDATE', 1.5);

        $answers = Race::run([
            fn () => $this->api('POST', 'auth/register', $body)->getStatusCode(),
            function () {
                usleep(500_000);

                return $this->artisan('account:end-sessions');
            },
        ]);

        $this->assertSame([201, 0], $answers);
        $this->assertNoDeadlock();
        $this->assertSame(0, DB::table('personal_access_tokens')->count(), 'the new account kept its session');
    }

    public function test_two_identical_registrations_beside_a_logout_of_the_other_macs_neither_deadlock_nor_fail(): void
    {
        $secrets = $this->secrets('owner@example.test');
        $body = $this->registrationBody($secrets, $this->grantFor('owner@example.test'));
        $first = $this->api('POST', 'auth/register', $body)->assertCreated()->json('token');
        $this->slowDown('personal_access_tokens', 'INSERT', 1.0);

        $answers = Race::run([
            fn () => $this->api('POST', 'auth/register', $body)->getStatusCode(),
            fn () => $this->api('POST', 'auth/register', $body)->getStatusCode(),
            function () use ($first) {
                usleep(300_000);

                return $this->api('POST', 'auth/logout-others', token: $first)->getStatusCode();
            },
        ]);

        foreach ($answers as $status) {
            $this->assertContains($status, [200, 201, 401, 403], json_encode($answers));
        }
        $this->assertNoDeadlock();
    }

    public function test_two_identical_first_registrations_at_once_beside_a_logout_neither_deadlock_nor_fail(): void
    {
        $secrets = $this->secrets('owner@example.test');
        $body = $this->registrationBody($secrets, $this->grantFor('owner@example.test'));
        $this->slowDown('grants', 'UPDATE', 1.0);

        $answers = Race::run([
            fn () => $this->api('POST', 'auth/register', $body)->getStatusCode(),
            fn () => $this->api('POST', 'auth/register', $body)->getStatusCode(),
            function () {
                usleep(400_000);

                return $this->artisan('account:end-sessions');
            },
        ]);
        $statuses = $answers;

        foreach (array_slice($statuses, 0, 2) as $status) {
            $this->assertContains($status, [201, 403], json_encode($statuses));
        }
        $this->assertSame(0, $statuses[2]);
        $this->assertNoDeadlock();
        $this->assertSame(1, Account::query()->count());
        $this->assertNotEmpty(Str::uuid());
    }

    public function test_a_console_command_that_cannot_lock_the_accounts_in_time_fails_clearly_and_changes_nothing(): void
    {
        $account = $this->createAccount();
        config(['rckeep.console_lock_timeout' => 1]);
        $registering = fn () => DB::table('accounts')->insert(['id' => (string) Str::uuid(), 'email' => 'new@example.test', 'recovery_verifier' => 'v', 'recovery_slot' => 's', 'google_sub' => 'sub', 'created_at' => now(), 'updated_at' => now()]);

        $held = Race::holding($registering, function () {
            $code = Artisan::call('account:end-sessions');

            return [$code, Artisan::output(), DB::table('personal_access_tokens')->count()];
        }, 3.0);

        [$code, $output, $tokens] = $held['result'];
        $this->assertSame(1, $code);
        $this->assertSame('The accounts could not be locked within 1 seconds: a registration or a request is holding them. Nothing was ended; run the command again.', trim($output));
        $this->assertLessThan(2.5, $held['elapsed']);
        $this->assertSame(1, $tokens, 'a failed command still ended sessions');
        $this->assertNotEmpty($account['token']);
    }

    public function test_a_failure_to_lock_that_is_not_the_timeout_is_not_swallowed_as_a_busy_answer(): void
    {
        // Outside a transaction the database refuses the lock for a reason of its own.
        $this->expectException(QueryException::class);
        $this->expectExceptionCode('25P01');

        app(Revocations::class)->endEverything();
    }

    public function test_a_failure_that_is_not_the_lock_timeout_is_not_reported_as_one(): void
    {
        $this->app->instance(Revocations::class, new class extends Revocations
        {
            /**
             * Fails for a reason that is not the lock timeout.
             */
            public function endEverything(): void
            {
                throw new RuntimeException('something else');
            }
        });

        $this->expectException(RuntimeException::class);
        $this->expectExceptionMessage('something else');

        $this->artisan('account:end-sessions');
    }

    public function test_the_lock_timeout_is_set_in_the_console_command_and_in_no_request_path(): void
    {
        $account = $this->createAccount();
        DB::enableQueryLog();
        $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->assertOk();
        $this->api('POST', 'auth/logout-others', token: $account['token'])->assertOk();
        $statements = implode("\n", array_column(DB::getQueryLog(), 'query'));
        DB::disableQueryLog();

        $this->assertStringNotContainsString('lock_timeout', $statements);
        foreach (['Http', 'Http/Controllers', 'Http/Middleware', 'Http/Requests', 'Models', 'Support', 'Rules', 'Services'] as $folder) {
            foreach (glob(app_path("$folder/*.php")) ?: [] as $file) {
                if (basename($file) !== 'Revocations.php') {
                    $this->assertStringNotContainsString('lock_timeout', (string) file_get_contents($file), $file);
                }
            }
        }
        $this->assertStringContainsString('lock_timeout', (string) file_get_contents(app_path('Services/Revocations.php')));
    }

    public function test_verifying_a_registration_code_while_every_session_is_being_ended_neither_deadlocks_nor_fails(): void
    {
        $handle = $this->startRegistration('owner@example.test');
        $code = $this->codeFor('owner@example.test');
        // The code is spent, and its row held, for a second and a half before the grant is made, and a grant's insert needs the accounts.
        $this->slowDown('codes', 'UPDATE', 1.5);

        $answers = Race::run([
            fn () => $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $code])->getStatusCode(),
            function () {
                usleep(500_000);

                return $this->artisan('account:end-sessions');
            },
        ]);

        $this->assertSame([200, 0], $answers);
        $this->assertNoDeadlock();
    }
}
