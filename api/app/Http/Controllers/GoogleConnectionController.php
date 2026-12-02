<?php

namespace App\Http\Controllers;

use App\Exceptions\ApiException;
use App\Http\Requests\CurrentPasswordRequest;
use App\Http\Requests\GoogleConnectRequest;
use App\Models\Account;
use App\Services\GoogleIdentity;
use App\Services\Revocations;
use App\Services\Throttle;
use App\Services\Verifiers;
use Illuminate\Database\UniqueConstraintViolationException;
use Illuminate\Http\JsonResponse;
use Illuminate\Support\Facades\DB;

/**
 * Connects and disconnects the one Google account of an account, each time against the current password and under the account's row lock.
 */
class GoogleConnectionController
{
    /**
     * Wires the pieces the settings need.
     *
     * @param  Throttle  $throttle  The limits on guessing the password
     * @param  Verifiers  $verifiers  The check of the current password's key
     * @param  GoogleIdentity  $google  The redemption of codes
     * @param  Revocations  $revocations  What a disconnection ends
     */
    public function __construct(
        private readonly Throttle $throttle,
        private readonly Verifiers $verifiers,
        private readonly GoogleIdentity $google,
        private readonly Revocations $revocations,
    ) {}

    /**
     * Connects the Google account the browser part proved, if it is free. Google is asked before the transaction, never inside it.
     *
     * @param  GoogleConnectRequest  $request  The current key and the browser part's result
     * @return JsonResponse The confirmation
     */
    public function connect(GoogleConnectRequest $request): JsonResponse
    {
        /** @var Account $caller */
        $caller = $request->user();
        $key = $request->string('current_auth_key')->toString();

        // Counted and checked first, so a wrong password never spends a Google code.
        $this->throttle->password($caller->id);
        $this->proven($caller, $key);

        $identity = $this->google->redeem($request->input('code'), $request->input('verifier'), $request->input('redirect'), $request->input('nonce'));

        try {
            DB::transaction(function () use ($caller, $key, $identity): void {
                $account = Account::lockedBySession($caller);
                $this->proven($account, $key);

                if ($account->google_sub !== null) {
                    throw new ApiException(409, 'google_connected');
                }

                $account->google_sub = $identity['sub'];
                $account->save();
            });
        } catch (UniqueConstraintViolationException) {
            throw new ApiException(409, 'google_in_use');
        }

        return response()->json(['status' => 'connected']);
    }

    /**
     * Disconnects Google and ends every Google challenge and approval.
     *
     * @param  CurrentPasswordRequest  $request  The current key
     * @return JsonResponse The confirmation
     */
    public function disconnect(CurrentPasswordRequest $request): JsonResponse
    {
        /** @var Account $caller */
        $caller = $request->user();
        $key = $request->string('current_auth_key')->toString();

        $this->throttle->password($caller->id);

        DB::transaction(function () use ($caller, $key): void {
            $account = Account::lockedBySession($caller);
            $this->proven($account, $key);

            if ($account->google_sub === null) {
                throw new ApiException(409, 'google_not_connected');
            }

            $account->google_sub = null;
            $account->save();
            $this->revocations->endGoogle($account);
        });

        return response()->json(['status' => 'disconnected']);
    }

    /**
     * Checks the current password's key; an account without a password is refused like a wrong one.
     *
     * @param  Account  $account  The account
     * @param  string  $authKey  The key the client sent
     */
    private function proven(Account $account, string $authKey): void
    {
        if (! $this->verifiers->password($account, $authKey)) {
            throw new ApiException(403, 'invalid_credentials');
        }
    }
}
