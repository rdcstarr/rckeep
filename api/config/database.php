<?php

return [

    'default' => env('DB_CONNECTION') ?: 'pgsql',

    'connections' => [

        'pgsql' => [
            'driver' => 'pgsql',
            'url' => env('DB_URL'),
            'host' => env('DB_HOST') ?: '127.0.0.1',
            'port' => env('DB_PORT') ?: '5432',
            'database' => env('DB_DATABASE') ?: 'rckeep',
            'username' => env('DB_USERNAME') ?: 'rckeep',
            'password' => env('DB_PASSWORD', ''),
            'charset' => 'utf8',
            'prefix' => '',
            'prefix_indexes' => true,
            'search_path' => 'public',
            'sslmode' => env('DB_SSLMODE', 'prefer'),
            // PostgreSQL's own message quotes the values of a failed statement; the application's never does.
            'mask_bindings_in_exception_messages' => true,
        ],

    ],

    'migrations' => [
        'table' => 'migrations',
        'update_date_on_publish' => true,
    ],

];
