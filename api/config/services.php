<?php

return [

    // Without a client id the Google endpoints say so and the app hides its button.
    'google' => [
        'client_id' => env('GOOGLE_CLIENT_ID'),
        'client_secret' => env('GOOGLE_CLIENT_SECRET'),
        'token_url' => env('GOOGLE_TOKEN_URL') ?: 'https://oauth2.googleapis.com/token',
    ],

    // Without a client id and its secret the GitHub endpoints say so and the app hides its button.
    'github' => [
        'client_id' => env('GITHUB_CLIENT_ID'),
        'client_secret' => env('GITHUB_CLIENT_SECRET'),
        'token_url' => env('GITHUB_TOKEN_URL') ?: 'https://github.com/login/oauth/access_token',
        'api_url' => env('GITHUB_API_URL') ?: 'https://api.github.com',
    ],

];
