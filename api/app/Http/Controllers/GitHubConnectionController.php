<?php

namespace App\Http\Controllers;

use App\Http\Requests\CurrentPasswordRequest;
use App\Http\Requests\GitHubConnectRequest;
use App\Models\Account;
use App\Services\GitHubIdentity;
use App\Services\Identities;
use App\Support\Provider;
use Illuminate\Http\JsonResponse;

/**
 * Connects and disconnects the one GitHub account of an account, each time against the current password and under the account's row lock.
 */
class GitHubConnectionController
{
    /**
     * Wires the pieces the settings need.
     *
     * @param  GitHubIdentity  $github  The redemption of codes
     * @param  Identities  $identities  The connection itself
     */
    public function __construct(
        private readonly GitHubIdentity $github,
        private readonly Identities $identities,
    ) {}

    /**
     * Connects the GitHub account the browser part proved, if it is free.
     *
     * @param  GitHubConnectRequest  $request  The current key and the browser part's result
     * @return JsonResponse The confirmation
     */
    public function connect(GitHubConnectRequest $request): JsonResponse
    {
        /** @var Account $caller */
        $caller = $request->user();

        $this->identities->connect(
            $caller,
            $request->string('current_auth_key')->toString(),
            Provider::GitHub,
            fn () => $this->github->redeem($request->input('code'), $request->input('seed'), $request->input('redirect')),
        );

        return response()->json(['status' => 'connected']);
    }

    /**
     * Disconnects GitHub and ends every GitHub challenge and approval.
     *
     * @param  CurrentPasswordRequest  $request  The current key
     * @return JsonResponse The confirmation
     */
    public function disconnect(CurrentPasswordRequest $request): JsonResponse
    {
        /** @var Account $caller */
        $caller = $request->user();

        $this->identities->disconnect($caller, $request->string('current_auth_key')->toString(), Provider::GitHub);

        return response()->json(['status' => 'disconnected']);
    }
}
