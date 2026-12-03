<?php

namespace Tests\Feature;

use Illuminate\Database\QueryException;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Schema;
use Illuminate\Support\Str;
use RuntimeException;
use Tests\TestCase;

/**
 * The schema is one migration, which refuses a database that already holds an earlier version's tables, and one that adds GitHub to it.
 */
class MigrationTest extends TestCase
{
    public function test_the_accounts_table_keeps_no_salt_because_the_mac_derives_it(): void
    {
        $this->assertFalse(Schema::hasColumn('accounts', 'kdf_salt'));
    }

    public function test_a_database_that_holds_an_earlier_version_is_refused_before_anything_is_created(): void
    {
        // Without its cache table the first thing the migration makes would succeed, so a late refusal leaves a trace.
        Schema::drop('cache');
        $migration = require database_path('migrations/2026_12_02_000000_create_the_schema.php');

        try {
            $migration->up();
            $this->fail('The migration made tables on top of an earlier version.');
        } catch (RuntimeException $e) {
            $this->assertStringEndsWith('Nothing was changed.', $e->getMessage());
        }

        $this->assertFalse(Schema::hasTable('cache'));
    }

    /**
     * Writes an account row with the columns the earlier version knew and nothing else.
     *
     * @param  array<string, mixed>  $over  Columns that replace the defaults
     * @return string The account's id
     */
    private function insertAccount(array $over = []): string
    {
        $id = (string) Str::uuid();
        DB::table('accounts')->insert($over + [
            'id' => $id, 'email' => "$id@example.test", 'kdf_m' => 262144, 'kdf_t' => 3, 'kdf_p' => 4, 'password_verifier' => 'v', 'password_slot' => 's',
            'recovery_verifier' => 'r', 'recovery_slot' => 'r', 'nonce' => 'n', 'created_at' => now(), 'updated_at' => now(),
        ]);

        return $over['id'] ?? $id;
    }

    /**
     * Writes a challenge row with the columns the earlier version knew and nothing else.
     *
     * @param  string  $accountId  The account it is for
     * @param  array<string, mixed>  $over  Columns that replace the defaults
     */
    private function insertChallenge(string $accountId, array $over = []): void
    {
        DB::table('google_challenges')->insert($over + [
            'id' => (string) Str::uuid(), 'secret_hash' => 'h', 'account_id' => $accountId, 'google_sub' => 'g', 'mac_name' => 'Mac', 'state' => 'waiting',
            'expires_at' => now()->addMinutes(10), 'created_at' => now(),
        ]);
    }

    public function test_rows_written_as_the_earlier_version_writes_them_still_fit(): void
    {
        $password = $this->insertAccount();
        $this->insertAccount(['password_verifier' => null, 'password_slot' => null, 'kdf_m' => null, 'kdf_t' => null, 'kdf_p' => null, 'google_sub' => 'g-only']);
        $this->insertChallenge($password);

        $this->assertSame(2, DB::table('accounts')->count());
        $this->assertSame(1, DB::table('google_challenges')->count());
    }

    public function test_a_challenge_has_exactly_one_identity(): void
    {
        $account = $this->insertAccount();

        foreach ([['google_sub' => 'g', 'github_id' => '1'], ['google_sub' => null, 'github_id' => null]] as $identities) {
            try {
                // A savepoint of its own, because the database aborts the whole transaction on a refused row.
                DB::transaction(fn () => $this->insertChallenge($account, $identities));
                $this->fail('A challenge with '.json_encode($identities).' was accepted.');
            } catch (QueryException $e) {
                $this->assertStringContainsString('google_challenges_one_identity', $e->getMessage());
            }
        }

        $this->insertChallenge($account, ['google_sub' => null, 'github_id' => '1']);
        $this->assertSame(1, DB::table('google_challenges')->count());
    }

    public function test_an_account_opens_with_a_password_google_or_github_and_one_with_none_cannot_exist(): void
    {
        $this->insertAccount(['password_verifier' => null, 'password_slot' => null, 'kdf_m' => null, 'kdf_t' => null, 'kdf_p' => null, 'github_id' => '1']);

        $this->expectException(QueryException::class);
        $this->expectExceptionMessage('accounts_password_together');

        $this->insertAccount(['password_verifier' => null, 'password_slot' => null, 'kdf_m' => null, 'kdf_t' => null, 'kdf_p' => null]);
    }

    public function test_a_github_identity_is_held_by_one_account_only(): void
    {
        $this->insertAccount(['github_id' => '1']);

        $this->expectException(QueryException::class);

        $this->insertAccount(['github_id' => '1']);
    }

    public function test_the_migration_is_taken_back_only_while_no_account_depends_on_github_alone_and_can_be_made_again(): void
    {
        $migration = require database_path('migrations/2026_12_03_000000_add_github_sign_in.php');
        $github = $this->insertAccount(['password_verifier' => null, 'password_slot' => null, 'kdf_m' => null, 'kdf_t' => null, 'kdf_p' => null, 'github_id' => '1']);
        $password = $this->insertAccount(['github_id' => '2']);
        $this->insertChallenge($password);
        $this->insertChallenge($password, ['google_sub' => null, 'github_id' => '2']);

        try {
            $migration->down();
            $this->fail('The migration was taken back under an account that only GitHub opens.');
        } catch (RuntimeException $e) {
            $this->assertStringEndsWith('Nothing was changed.', $e->getMessage());
        }
        $this->assertTrue(Schema::hasColumn('accounts', 'github_id'));

        DB::table('accounts')->where('id', $github)->delete();
        $migration->down();

        foreach (['accounts', 'codes', 'grants', 'google_challenges'] as $table) {
            $this->assertFalse(Schema::hasColumn($table, 'github_id'), $table);
        }
        $this->assertSame(['g'], DB::table('google_challenges')->pluck('google_sub')->all());

        $migration->up();

        foreach (['accounts', 'codes', 'grants', 'google_challenges'] as $table) {
            $this->assertTrue(Schema::hasColumn($table, 'github_id'), $table);
        }
        $this->assertSame(1, DB::table('accounts')->count());
    }
}
