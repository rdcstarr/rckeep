<?php

namespace App\Http\Controllers;

use App\Exceptions\ApiException;
use App\Http\Requests\ChallengeCodeRequest;
use App\Http\Requests\RecoverRequest;
use App\Models\Account;
use App\Services\Accounts;
use App\Services\Codes;
use App\Services\Grants;
use App\Services\Throttle;
use App\Services\Verifiers;
use Illuminate\Http\JsonResponse;
use Illuminate\Support\Facades\DB;

/**
 * Forgot password: the right words earn a mailed code, and the code earns the recovery slot and a grant to set a new password.
 */
class RecoveryController
{
    /**
     * Wires the pieces recovery needs.
     *
     * @param  Throttle  $throttle  The limits on guessing
     * @param  Verifiers  $verifiers  The check of the words' key
     * @param  Codes  $codes  The mailed codes
     * @param  Grants  $grants  The single-use grants
     * @param  Accounts  $accounts  Reads the slot back
     */
    public function __construct(
        private readonly Throttle $throttle,
        private readonly Verifiers $verifiers,
        private readonly Codes $codes,
        private readonly Grants $grants,
        private readonly Accounts $accounts,
    ) {}

    /**
     * Checks the words' key and, only if it is right, mails a code and returns the challenge it belongs to.
     *
     * @param  RecoverRequest  $request  The address and the key derived from the 24 words
     * @return JsonResponse The challenge
     */
    public function start(RecoverRequest $request): JsonResponse
    {
        $email = $request->email();
        $this->throttle->guess($request, 'recover', $email);

        $account = Account::query()->where('email', $email)->first();

        if (! $this->verifiers->recovery($account, $request->string('rec_auth')->toString())) {
            throw new ApiException(403, 'invalid_credentials');
        }

        $this->throttle->mail($request, 'recover', $email);

        // The check above read the row unlocked; the code is made only if the key still opens the account once it is locked.
        $challenge = DB::transaction(function () use ($account, $email, $request): ?string {
            $locked = Account::locked($account->id);

            return $locked?->email === $email && $this->verifiers->recovery($locked, $request->string('rec_auth')->toString())
                ? $this->codes->issueFor('recover', $locked)
                : null;
        });

        return $challenge === null ? throw new ApiException(403, 'invalid_credentials') : response()->json(['challenge' => $challenge]);
    }

    /**
     * Spends the code and hands over the recovery slot with a grant that can set a new password once, all under the account's row lock.
     *
     * @param  ChallengeCodeRequest  $request  The challenge and its code
     * @return JsonResponse The account id, the recovery slot and the grant
     */
    public function verify(ChallengeCodeRequest $request): JsonResponse
    {
        $handle = $request->string('challenge')->toString();
        $found = $this->codes->find('recover', $handle);

        if ($found === null) {
            $this->throttle->failed($request, 'recover-verify');
        }

        $opened = DB::transaction(function () use ($found, $handle, $request): ?array {
            $account = $found?->account_id === null ? null : Account::locked($found->account_id);
            $spent = $this->codes->redeem('recover', $handle, $request->string('code')->toString(), $account);

            if ($spent === null || $account === null) {
                return null;
            }

            return [
                'account_id' => $account->id,
                'recovery_slot' => $this->accounts->recoverySlot($account),
                'grant' => $this->grants->issue(Grants::RESET, ['account_id' => $account->id]),
                'expires_in' => (int) config('rckeep.grant_ttl.reset'),
            ];
        });

        return $opened === null ? throw new ApiException(403, 'invalid_code') : response()->json($opened);
    }
}
