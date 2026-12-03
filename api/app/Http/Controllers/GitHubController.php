<?php

namespace App\Http\Controllers;

use App\Http\Requests\GitHubCodeRequest;
use App\Services\GitHubIdentity;
use App\Services\Identities;
use App\Support\Provider;
use Illuminate\Http\JsonResponse;

/**
 * Signing in with GitHub: it proves who somebody is, and never vouches for an address, so a new identity always needs a mailed code.
 */
class GitHubController
{
    /**
     * Wires the pieces GitHub sign-in needs.
     *
     * @param  GitHubIdentity  $github  The redemption of codes
     * @param  Identities  $identities  What a proven identity earns
     */
    public function __construct(
        private readonly GitHubIdentity $github,
        private readonly Identities $identities,
    ) {}

    /**
     * Tells the app whether to show Continue with GitHub.
     *
     * @return JsonResponse The client id, or null when GitHub is not set up
     */
    public function show(): JsonResponse
    {
        return response()->json(['client_id' => $this->github->clientId()]);
    }

    /**
     * Redeems the browser part's code and answers by who the identity is: a challenge, or a pending handle.
     *
     * @param  GitHubCodeRequest  $request  The code with its seed, redirect and the Mac's name
     * @return JsonResponse One of the answers, or a refusal
     */
    public function store(GitHubCodeRequest $request): JsonResponse
    {
        return $this->identities->signIn(
            $request,
            Provider::GitHub,
            fn () => $this->github->redeem($request->input('code'), $request->input('seed'), $request->input('redirect')),
            (string) ($request->input('name') ?? 'Mac'),
        );
    }
}
