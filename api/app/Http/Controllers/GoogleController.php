<?php

namespace App\Http\Controllers;

use App\Http\Requests\GoogleCodeRequest;
use App\Services\GoogleIdentity;
use App\Services\Identities;
use App\Support\Provider;
use Illuminate\Http\JsonResponse;

/**
 * Signing in with Google: it proves who somebody is, and what that earns depends on who the identity is.
 */
class GoogleController
{
    /**
     * Wires the pieces Google sign-in needs.
     *
     * @param  GoogleIdentity  $google  The redemption of codes
     * @param  Identities  $identities  What a proven identity earns
     */
    public function __construct(
        private readonly GoogleIdentity $google,
        private readonly Identities $identities,
    ) {}

    /**
     * Tells the app whether to show Continue with Google.
     *
     * @return JsonResponse The client id, or null when Google is not set up
     */
    public function show(): JsonResponse
    {
        return response()->json(['client_id' => $this->google->configured() ? config('services.google.client_id') : null]);
    }

    /**
     * Redeems the browser part's code and answers by who the identity is: a challenge, a registration grant, or a pending handle.
     *
     * @param  GoogleCodeRequest  $request  The code with its verifier, redirect, nonce and the Mac's name
     * @return JsonResponse One of the three answers, or a refusal
     */
    public function store(GoogleCodeRequest $request): JsonResponse
    {
        return $this->identities->signIn(
            $request,
            Provider::Google,
            fn () => $this->google->redeem($request->input('code'), $request->input('verifier'), $request->input('redirect'), $request->input('nonce')),
            (string) ($request->input('name') ?? 'Mac'),
        );
    }
}
