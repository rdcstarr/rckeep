<?php

namespace Tests;

use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Foundation\Testing\TestCase as BaseTestCase;
use Illuminate\Support\Facades\Http;
use Illuminate\Support\Facades\Mail;

abstract /**
 * The base of every test: a migrated PostgreSQL, mail captured and no request allowed out of the process.
 */
class TestCase extends BaseTestCase
{
    use RefreshDatabase;

    // Mockery is not a dependency; the console output of the migrations need not be mocked.
    public $mockConsoleOutput = false;

    /**
     * Starts every test with mail captured and no request allowed to leave the process unless the test fakes it.
     */
    protected function setUp(): void
    {
        parent::setUp();

        Mail::fake();
        Http::preventStrayRequests();
    }
}
