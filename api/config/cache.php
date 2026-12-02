<?php

return [

    // Rate limits live here; `database` is shared by every PHP-FPM worker, `array` is for tests.
    'default' => env('CACHE_STORE') ?: 'database',

    'stores' => [

        'array' => [
            'driver' => 'array',
            'serialize' => false,
        ],

        'database' => [
            'driver' => 'database',
            'connection' => null,
            'table' => 'cache',
            'lock_connection' => null,
            'lock_table' => 'cache_locks',
        ],

    ],

    'prefix' => 'rckeep-cache-',

];
