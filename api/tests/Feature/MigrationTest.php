<?php

namespace Tests\Feature;

use Illuminate\Support\Facades\Schema;
use RuntimeException;
use Tests\TestCase;

/**
 * The schema is one migration, which refuses a database that already holds an earlier version's tables.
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
}
