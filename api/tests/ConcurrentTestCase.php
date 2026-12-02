<?php

namespace Tests;

use Illuminate\Foundation\Testing\DatabaseTruncation;
use Illuminate\Foundation\Testing\TestCase as BaseTestCase;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Http;
use Illuminate\Support\Facades\Mail;
use Illuminate\Support\Facades\Schema;

/**
 * A test whose processes must see each other's committed rows, so it cannot hide in a transaction; it empties every table when it ends.
 */
abstract class ConcurrentTestCase extends BaseTestCase
{
    use DatabaseTruncation;

    // Mockery is not a dependency; the console output of the migrations need not be mocked.
    public $mockConsoleOutput = false;

    /**
     * Starts with mail captured and no request leaving the process, like every test.
     */
    protected function setUp(): void
    {
        parent::setUp();

        Mail::fake();
        Http::preventStrayRequests();
    }

    /**
     * Leaves the database as empty as the next test expects to find it.
     */
    protected function tearDown(): void
    {
        $tables = array_map(fn (array $t) => '"'.$t['name'].'"', array_filter(Schema::getTables(), fn (array $t) => $t['name'] !== 'migrations'));
        DB::statement('TRUNCATE '.implode(', ', $tables).' CASCADE');

        parent::tearDown();
    }
}
