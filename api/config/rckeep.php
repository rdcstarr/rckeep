<?php

return [

    // 32 random bytes, base64: the pepper and the key wrapped slots rest under are derived from it. It lives outside the database and its dumps.
    'server_key' => env('RCKEEP_SERVER_KEY'),

    // Bumped only when a client and a server could no longer understand each other.
    'protocol' => 2,

    // Clients below this answer 426; `health` answers every version.
    'min_client_version' => env('RCKEEP_MIN_CLIENT_VERSION') ?: '0.3.6',

    // One line written at deploy; `health` reports it, or null when the file is absent.
    'commit_file' => base_path('COMMIT'),

    'registration' => [
        'open' => filter_var(env('REGISTRATION_OPEN'), FILTER_VALIDATE_BOOLEAN),
        // Comma separated; these may register while registration is closed.
        'emails' => array_values(array_filter(array_map(
            static fn (string $email): string => strtolower(trim($email)),
            explode(',', (string) env('REGISTRATION_EMAILS', '')),
        ))),
    ],

    // The one set of Argon2id parameters the server accepts and serves, so no account stands out.
    'kdf' => [
        'm' => 262144,
        't' => 3,
        'p' => 4,
    ],

    // Seconds a mailed code lives and the wrong guesses it survives.
    'code' => [
        'ttl' => 600,
        'tries' => 5,
    ],

    // Mails an hour: `own` per address, purpose and network; `shared` per address and purpose from anybody, past which every
    // network still has `reserved`, until `most`. For registrations also `network` per network and `total` of all together.
    'mails' => [
        'own' => 5,
        'shared' => 5,
        'reserved' => 2,
        'most' => 20,
        'network' => 20,
        'total' => 500,
    ],

    // Seconds a single-use grant lives.
    'grant_ttl' => [
        'register' => 1800,
        'reset' => 600,
    ],

    // A Google or GitHub challenge and its approval: seconds alive, failed proofs allowed, and how many one account may open in that time.
    'approval' => [
        'ttl' => 600,
        'tries' => 5,
        'open' => 5,
    ],

    // Attempts per window in seconds. `address` is per client address and scope, `email_address` per email and address, and
    // `email` per email from anywhere: past `max` every network still has `reserved`, so a stranger cannot lock the owner
    // out, until `most`. `account_password` is per account for the current password, `failed` per address for requests that
    // prove nothing, `logout_others` per session. An IPv6 address is counted by its /64, and its /56 and /48 have 4 and 16 times as much.
    'throttle' => [
        'address' => ['max' => 30, 'seconds' => 600],
        'email_address' => ['max' => 10, 'seconds' => 600],
        'email' => ['max' => 100, 'reserved' => 3, 'most' => 1000, 'seconds' => 600],
        'account_password' => ['max' => 10, 'seconds' => 600],
        'failed' => ['max' => 30, 'seconds' => 600],
        'logout_others' => ['max' => 5, 'seconds' => 600],
    ],

    // Days a session lives unused.
    'session_idle_days' => 180,

    // Whose forwarded address counts, comma separated: empty trusts nobody, so behind nginx on the same host the
    // socket's address is the client's, and under Docker the proxy's address must be named here.
    'trusted_proxies' => array_values(array_filter(array_map('trim', explode(',', (string) env('TRUSTED_PROXIES', ''))))),

    // Seconds a console command waits for the accounts' table before it gives up; request paths never set a lock timeout.
    'console_lock_timeout' => 5,

    // Rows a vault may hold, tombstones included.
    'max_items' => 200,

    // How far above the stored revision a write may go: a Mac jumps over what a restored backup forgot, and no further.
    'revision_step' => 1_000_000,

];
