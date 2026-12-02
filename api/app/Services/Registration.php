<?php

namespace App\Services;

use App\Models\Account;
use App\Support\Email;

/**
 * Who may open an account: whatever the operator's configuration allows, and only an address with none.
 */
class Registration
{
    /**
     * Tells whether the configuration lets an address register, whether or not it already has an account.
     *
     * @param  string  $email  The normalised address
     * @return bool True when registration is open or the address is listed
     */
    public function allows(string $email): bool
    {
        $listed = array_map(fn (string $listed) => Email::normalize($listed), (array) config('rckeep.registration.emails'));

        return (bool) config('rckeep.registration.open') || in_array($email, $listed, true);
    }

    /**
     * Tells whether an address may register now.
     *
     * @param  string  $email  The normalised address
     * @return bool True when the configuration allows it and no account has it
     */
    public function mayRegister(string $email): bool
    {
        // Both are asked whatever the first answer, so an address that may not register costs the same statements as one that may.
        $allowed = $this->allows($email);
        $taken = Account::query()->where('email', $email)->exists();

        return $allowed && ! $taken;
    }
}
