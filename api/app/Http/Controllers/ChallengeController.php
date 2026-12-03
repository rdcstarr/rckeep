<?php

namespace App\Http\Controllers;

use App\Http\Requests\ChallengeRecoverRequest;
use App\Http\Requests\ChallengeResultRequest;
use App\Services\Approvals;
use App\Services\Throttle;
use Illuminate\Http\JsonResponse;

/**
 * What the new Mac does with the challenge a provider's sign-in gave it, whichever provider that was.
 */
class ChallengeController
{
    /**
     * Wires the pieces a challenge needs.
     *
     * @param  Throttle  $throttle  The limits on guessing
     * @param  Approvals  $approvals  The challenges
     */
    public function __construct(
        private readonly Throttle $throttle,
        private readonly Approvals $approvals,
    ) {}

    /**
     * Tells the new Mac what became of its challenge; waiting costs it nothing.
     *
     * @param  ChallengeResultRequest  $request  The challenge, its secret and the proof of the six words
     * @return JsonResponse Waiting, ended, or the approval's ciphertext with a session
     */
    public function result(ChallengeResultRequest $request): JsonResponse
    {
        return response()->json($this->throttle->guarded($request, 'challenge', 'invalid_challenge', fn () => $this->approvals->result(
            $request->input('challenge'), $request->input('secret'), $request->input('appr_auth'),
        )));
    }

    /**
     * Opens a challenge with the account's 24 words, without a mailed code.
     *
     * @param  ChallengeRecoverRequest  $request  The challenge, its secret and the words' key
     * @return JsonResponse The recovery slot and a session
     */
    public function recover(ChallengeRecoverRequest $request): JsonResponse
    {
        return response()->json($this->throttle->guarded($request, 'challenge', 'invalid_challenge', fn () => $this->approvals->recover(
            $request->input('challenge'), $request->input('secret'), $request->input('rec_auth'),
        )));
    }
}
