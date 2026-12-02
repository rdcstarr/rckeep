<?php

namespace App\Http\Controllers;

use App\Models\Account;
use App\Services\Revocations;
use App\Services\Throttle;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\DB;

/**
 * Ends sessions: this Mac's, or every other Mac's, each under the account's row lock.
 */
class SessionController
{
    /**
     * Ends the session the request came with.
     *
     * @param  Request  $request  An authenticated request
     * @return JsonResponse An empty confirmation
     */
    public function logout(Request $request): JsonResponse
    {
        /** @var Account $caller */
        $caller = $request->user();

        DB::transaction(function () use ($caller): void {
            Account::lockedBySession($caller);
            $caller->currentAccessToken()->delete();
        });

        return response()->json(['status' => 'ended']);
    }

    /**
     * Ends every other session and what one could have approved, keeping this Mac signed in. A code or a grant that waits proves
     * more than a session does, so it stays: with one the owner can always get back in and end the session that keeps asking this.
     *
     * @param  Request  $request  An authenticated request
     * @param  Revocations  $revocations  Everything an end touches
     * @param  Throttle  $throttle  The limit on asking
     * @return JsonResponse An empty confirmation
     */
    public function others(Request $request, Revocations $revocations, Throttle $throttle): JsonResponse
    {
        /** @var Account $caller */
        $caller = $request->user();
        $session = (int) $caller->currentAccessToken()->getKey();

        $throttle->logoutOthers($session);
        DB::transaction(fn () => $revocations->endOthers(Account::lockedBySession($caller), $session));

        return response()->json(['status' => 'ended']);
    }
}
