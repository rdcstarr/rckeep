<?php

return [

    // Without a client id the Google endpoints say so and the app hides its button.
    'google' => [
        'client_id' => env('GOOGLE_CLIENT_ID'),
        'client_secret' => env('GOOGLE_CLIENT_SECRET'),
        'token_url' => env('GOOGLE_TOKEN_URL') ?: 'https://oauth2.googleapis.com/token',
    ],

];
