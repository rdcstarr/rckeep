<?php

return [

    'code' => [
        'subject' => 'Your Rckeep code for :server',
        'title' => 'Your code',
        'purpose' => [
            'register' => 'create your account',
            'login' => 'sign in on a new Mac',
            'recover' => 'reset your password',
        ],
        'use' => 'Type it in Rckeep to :purpose.',
        'only' => 'It is for the server :server. Type it only where Rckeep names that server.',
        'works' => 'It works for :minutes minutes and only once.',
        'unasked' => [
            'register' => 'If you did not ask for it, ignore this message: without the code no account is made.',
            'login' => "If this was not you, someone knows your password. Give nobody this code, and change the password in Rckeep's Settings.",
            'recover' => 'If this was not you, someone has your recovery words. Give nobody this code.',
        ],
        'footer' => 'An encrypted archive on your own storage.',
    ],

];
