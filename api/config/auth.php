<?php

use App\Models\Account;

return [

    // Sanctum registers the `sanctum` guard itself; nothing here is a browser session.
    'defaults' => [
        'guard' => 'sanctum',
        'passwords' => null,
    ],

    'guards' => [
        'sanctum' => ['driver' => 'sanctum', 'provider' => 'users'],
    ],

    'providers' => [
        'users' => [
            'driver' => 'eloquent',
            'model' => Account::class,
        ],
    ],

];
