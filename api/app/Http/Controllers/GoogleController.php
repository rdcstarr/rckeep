<?php

namespace App\Http\Controllers;

use App\Exceptions\ApiException;
use App\Http\Requests\GoogleCodeRequest;
use App\Http\Requests\GoogleRecoverRequest;
use App\Http\Requests\GoogleResultRequest;
use App\Models\Account;
use App\Services\Approvals;
use App\Services\Codes;
use App\Services\GoogleIdentity;
use App\Services\Grants;
use App\Services\Registration;
use App\Services\Throttle;
use App\Support\Secret;
use Illuminate\Http\JsonResponse;

/**
 * Signing in with Google: it proves who somebody is, and what that earns depends on who the identity is.
 */
class GoogleController
{
    /**
     * Wires the pieces Google sign-in needs.
     *
     * @param  Throttle  $throttle  The limits on guessing
     * @param  GoogleIdentity  $google  The redemption of codes
     * @param  Approvals  $approvals  The challenges
     * @param  Registration  $registration  Who may register
     * @param  Grants  $grants  The single-use grants
     * @param  Codes  $codes  The mailed codes
     */
    public function __construct(
        private readonly Throttle $throttle,
        private readonly GoogleIdentity $google,
        private readonly Approvals $approvals,
        private readonly Registration $registration,
        private readonly Grants $grants,
        private readonly Codes $codes,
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
        $this->throttle->guess($request, 'google');

        // Google is asked before anything is locked: a slow answer must not hold an account's row.
        $identity = $this->google->redeem($request->input('code'), $request->input('verifier'), $request->input('redirect'), $request->input('nonce'));
        $name = (string) ($request->input('name') ?? 'Mac');
        $known = Account::query()->where('google_sub', $identity['sub'])->first();

        if ($known !== null) {
            return response()->json(['status' => 'challenge'] + $this->approvals->open($known, $name));
        }

        $email = $identity['email'];

        if ($identity['authoritative']) {
            if (Account::query()->where('email', $email)->exists()) {
                throw new ApiException(403, 'address_has_account');
            }

            if (! $this->registration->allows($email)) {
                throw new ApiException(403, 'registration_closed');
            }

            return response()->json([
                'status' => 'registration',
                'grant' => $this->grants->issue(Grants::REGISTER, ['email' => $email, 'google_sub' => $identity['sub']]),
                'email' => $email,
            ]);
        }

        // Google does not vouch for this address, so a mailed code must. The answer is the same whether or not a mail went.
        $mail = $this->throttle->mail($request, 'register', $email);
        $handle = Secret::make();
        defer(fn () => $this->codes->issueRegistration($email, $handle, $this->registration->allows($email), $this->registration->mayRegister($email) && $mail, $identity['sub']));

        return response()->json(['status' => 'pending', 'handle' => $handle, 'email' => $email]);
    }

    /**
     * Tells the new Mac what became of its challenge; waiting costs it nothing.
     *
     * @param  GoogleResultRequest  $request  The challenge, its secret and the proof of the six words
     * @return JsonResponse Waiting, ended, or the approval's ciphertext with a session
     */
    public function result(GoogleResultRequest $request): JsonResponse
    {
        return response()->json($this->throttle->guarded($request, 'challenge', 'invalid_challenge', fn () => $this->approvals->result(
            $request->input('challenge'), $request->input('secret'), $request->input('appr_auth'),
        )));
    }

    /**
     * Opens a challenge with the account's 24 words, without a mailed code.
     *
     * @param  GoogleRecoverRequest  $request  The challenge, its secret and the words' key
     * @return JsonResponse The recovery slot and a session
     */
    public function recover(GoogleRecoverRequest $request): JsonResponse
    {
        return response()->json($this->throttle->guarded($request, 'challenge', 'invalid_challenge', fn () => $this->approvals->recover(
            $request->input('challenge'), $request->input('secret'), $request->input('rec_auth'),
        )));
    }
}
