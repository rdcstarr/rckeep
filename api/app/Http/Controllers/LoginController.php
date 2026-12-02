<?php

namespace App\Http\Controllers;

use App\Exceptions\ApiException;
use App\Http\Requests\ChallengeCodeRequest;
use App\Http\Requests\LoginRequest;
use App\Models\Account;
use App\Services\Accounts;
use App\Services\Codes;
use App\Services\Throttle;
use App\Services\Verifiers;
use Illuminate\Http\JsonResponse;
use Illuminate\Support\Facades\DB;

/**
 * Signs a new Mac in: the right password earns a mailed code, and the code earns a session and the password slot.
 */
class LoginController
{
    /**
     * Wires the pieces sign-in needs.
     *
     * @param  Throttle  $throttle  The limits on guessing
     * @param  Verifiers  $verifiers  The check of the password's key
     * @param  Codes  $codes  The mailed codes
     * @param  Accounts  $accounts  Reads the slot back
     */
    public function __construct(
        private readonly Throttle $throttle,
        private readonly Verifiers $verifiers,
        private readonly Codes $codes,
        private readonly Accounts $accounts,
    ) {}

    /**
     * Checks the password's key and, only if it is right, mails a code and returns the challenge it belongs to.
     *
     * @param  LoginRequest  $request  The address and the key derived from the password
     * @return JsonResponse The challenge
     */
    public function login(LoginRequest $request): JsonResponse
    {
        $email = $request->email();
        $this->throttle->guess($request, 'login', $email);

        $account = Account::query()->where('email', $email)->first();

        // One hash whether the account exists, has a password or not; a wrong answer is the same refusal for all three.
        if (! $this->verifiers->password($account, $request->string('auth_key')->toString())) {
            throw new ApiException(403, 'invalid_credentials');
        }

        $this->throttle->mail($request, 'login', $email);

        // The check above read the row unlocked; the code is made only if the key still opens the account once it is locked.
        $challenge = DB::transaction(function () use ($account, $email, $request): ?string {
            $locked = Account::locked($account->id);

            return $locked?->email === $email && $this->verifiers->password($locked, $request->string('auth_key')->toString())
                ? $this->codes->issueFor('login', $locked)
                : null;
        });

        return $challenge === null ? throw new ApiException(403, 'invalid_credentials') : response()->json(['challenge' => $challenge]);
    }

    /**
     * Spends the code and starts the session, all under the account's row lock.
     *
     * @param  ChallengeCodeRequest  $request  The challenge and its code
     * @return JsonResponse The session, the account id, the parameters and the password slot
     */
    public function verify(ChallengeCodeRequest $request): JsonResponse
    {
        $handle = $request->string('challenge')->toString();
        $found = $this->codes->find('login', $handle);

        if ($found === null) {
            $this->throttle->failed($request, 'login-verify');
        }

        // The count of a wrong guess is written inside the transaction and the refusal thrown after it, so the count stands.
        $opened = DB::transaction(function () use ($found, $handle, $request): ?array {
            $account = $found?->account_id === null ? null : Account::locked($found->account_id);
            $spent = $this->codes->redeem('login', $handle, $request->string('code')->toString(), $account);

            if ($spent === null || $account === null || ! $account->hasPassword()) {
                return null;
            }

            return [
                'token' => $account->startSession($request->input('name') ?? 'Mac'),
                'account_id' => $account->id,
                'kdf' => ['m' => $account->kdf_m, 't' => $account->kdf_t, 'p' => $account->kdf_p],
                'password_slot' => $this->accounts->passwordSlot($account),
            ];
        });

        return $opened === null ? throw new ApiException(403, 'invalid_code') : response()->json($opened);
    }
}
