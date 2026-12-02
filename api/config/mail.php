<?php

return [

    'default' => env('MAIL_MAILER') ?: 'smtp',

    'mailers' => [

        'smtp' => [
            'transport' => 'smtp',
            'scheme' => env('MAIL_SCHEME'),
            // Without it the mailer goes on in clear, password and codes, when STARTTLS is not offered or was taken out on the way.
            'require_tls' => env('MAIL_REQUIRE_TLS') !== false,
            'host' => env('MAIL_HOST') ?: '127.0.0.1',
            'port' => env('MAIL_PORT') ?: 587,
            'username' => env('MAIL_USERNAME'),
            'password' => env('MAIL_PASSWORD'),
            'timeout' => 10,
            'local_domain' => env('MAIL_EHLO_DOMAIN') ?: 'rckeep.com',
        ],

        'log' => [
            'transport' => 'log',
            'channel' => env('MAIL_LOG_CHANNEL'),
        ],

        'array' => [
            'transport' => 'array',
        ],

    ],

    'from' => [
        'address' => env('MAIL_FROM_ADDRESS') ?: 'noreply@rckeep.com',
        'name' => env('MAIL_FROM_NAME') ?: 'Rckeep',
    ],

    'reply_to' => [
        'address' => env('MAIL_REPLY_TO_ADDRESS') ?: 'hi@rckeep.com',
        'name' => env('MAIL_REPLY_TO_NAME') ?: 'Rckeep',
    ],

];
