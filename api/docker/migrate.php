<?php

// Runs the migrations while holding a PostgreSQL advisory lock, so containers started together on an empty database
// take turns: the first makes the schema and the others find nothing left to do. `migrate --isolated` cannot do
// this, because it keeps its lock in the cache table, which an empty database does not have yet.
// A migration that fails is one line on stderr and exit status 1: the server must not start on a schema it did not make.

use Illuminate\Contracts\Console\Kernel;
use Illuminate\Support\Facades\Artisan;
use Illuminate\Support\Facades\DB;

require __DIR__.'/../vendor/autoload.php';

try {
    $app = require __DIR__.'/../bootstrap/app.php';
    $app->make(Kernel::class)->bootstrap();

    // The lock belongs to this connection, which the migrator uses too, and ends with it.
    DB::select('select pg_advisory_lock(?::bigint)', [crc32('rckeep:migrate')]);

    $status = Artisan::call('migrate', ['--force' => true, '--no-interaction' => true]);
    echo Artisan::output();
} catch (Throwable $e) {
    fwrite(STDERR, 'The migrations failed: '.strtok($e->getMessage(), "\n").PHP_EOL);
    exit(1);
}

exit($status);
