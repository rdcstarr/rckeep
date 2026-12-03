<?php

namespace App\Http\Controllers;

use App\Http\Requests\CurrentPasswordRequest;
use App\Http\Requests\GoogleConnectRequest;
use App\Models\Account;
use App\Services\GoogleIdentity;
use App\Services\Identities;
use App\Support\Provider;
use Illuminate\Http\JsonResponse;

/**
 * Connects and disconnects the one Google account of an account, each time against the current password and under the account's row lock.
 */
class GoogleConnectionController
{
    /**
     * Wires the pieces the settings need.
     *
     * @param  GoogleIdentity  $google  The redemption of codes
     * @param  Identities  $identities  The connection itself
     */
    public function __construct(
        private readonly GoogleIdentity $google,
        private readonly Identities $identities,
    ) {}

    /**
     * Connects the Google account the browser part proved, if it is free.
     *
     * @param  GoogleConnectRequest  $request  The current key and the browser part's result
     * @return JsonResponse The confirmation
     */
    public function connect(GoogleConnectRequest $request): JsonResponse
    {
        /** @var Account $caller */
        $caller = $request->user();

        $this->identities->connect(
            $caller,
            $request->string('current_auth_key')->toString(),
            Provider::Google,
            fn () => $this->google->redeem($request->input('code'), $request->input('verifier'), $request->input('redirect'), $request->input('nonce')),
        );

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

        $this->identities->disconnect($caller, $request->string('current_auth_key')->toString(), Provider::Google);

        return response()->json(['status' => 'disconnected']);
    }
}
