<?php

namespace App\Services;

use App\Models\Account;
use App\Support\B64;
use App\Support\ServerKey;

/**
 * Checks a secret a Mac derived against the keyed hash the service kept, doing the same work whatever the account.
 */
class Verifiers
{
    // What an unknown address is checked against, as long as an account's binding, so the work is the same and no account's is used.
    private const NOBODY = '00000000-0000-0000-0000-000000000000.0000000000000000000000000000000000000000000';

    /**
     * Wires the server key.
     *
     * @param  ServerKey  $server  The pepper's owner
     */
    public function __construct(private readonly ServerKey $server) {}

    /**
     * Keys the hash of a secret for storage, bound to the row it belongs to.
     *
     * @param  string  $kind  `password`, `recovery` or `approval`
     * @param  string  $ownerId  The account's binding, or the challenge's id for an approval, so a hash copied to another row proves nothing
     * @param  string  $secret  The secret as the client sent it, base64url
     * @return string The keyed hash to store
     */
    public function make(string $kind, string $ownerId, string $secret): string
    {
        return $this->server->mac("verifier:$kind:$ownerId", (string) B64::decode($secret));
    }

    /**
     * Checks a password-derived secret; an unknown or passwordless account is checked against a dummy all the same.
     *
     * @param  Account|null  $account  The account asked about, if there is one
     * @param  string  $authKey  The secret the client sent
     * @return bool True when the account has a password and the secret is its one
     */
    public function password(?Account $account, string $authKey): bool
    {
        return $this->check($account?->password_verifier, 'password', $account?->binding(), $authKey);
    }

    /**
     * Checks a recovery-derived secret, the same way.
     *
     * @param  Account|null  $account  The account asked about, if there is one
     * @param  string  $recAuth  The secret the client sent
     * @return bool True when the secret is the account's recovery one
     */
    public function recovery(?Account $account, string $recAuth): bool
    {
        return $this->check($account?->recovery_verifier, 'recovery', $account?->binding(), $recAuth);
    }

    /**
     * Compares a candidate with a stored hash, hashing once and comparing in constant time even with nothing stored.
     *
     * @param  string|null  $stored  The stored keyed hash, if any
     * @param  string  $kind  What the secret is for
     * @param  string|null  $ownerId  The row the hash is bound to, if there is one
     * @param  string  $secret  The client's secret
     * @return bool True when something was stored and it equals the candidate
     */
    private function check(?string $stored, string $kind, ?string $ownerId, string $secret): bool
    {
        $candidate = $this->make($kind, $ownerId ?? self::NOBODY, $secret);

        return hash_equals($stored ?? $candidate, $candidate) && $stored !== null;
    }
}
