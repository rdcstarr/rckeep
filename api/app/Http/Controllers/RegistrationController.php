<?php

namespace App\Http\Controllers;

use App\Exceptions\ApiException;
use App\Http\Requests\EmailRequest;
use App\Http\Requests\RegisterRequest;
use App\Http\Requests\RegisterVerifyRequest;
use App\Services\Accounts;
use App\Services\Codes;
use App\Services\Grants;
use App\Services\Registration;
use App\Services\Throttle;
use App\Support\Secret;
use Illuminate\Http\JsonResponse;
use Illuminate\Support\Facades\DB;

/**
 * Opens an account: a mailed code proves the address, a grant carries that proof, and the account is made from the grant.
 */
class RegistrationController
{
    /**
     * Wires the pieces registration needs.
     *
     * @param  Throttle  $throttle  The limits on guessing and on mails
     * @param  Codes  $codes  The mailed codes
     * @param  Registration  $registration  Who may register
     * @param  Grants  $grants  The single-use grants
     * @param  Accounts  $accounts  Account creation
     */
    public function __construct(
        private readonly Throttle $throttle,
        private readonly Codes $codes,
        private readonly Registration $registration,
        private readonly Grants $grants,
        private readonly Accounts $accounts,
    ) {}

    /**
     * Answers with a handle for every address. Whether the address may register, the code and the mail are all work done
     * after the response has left, so the request costs the same whatever the address.
     *
     * @param  EmailRequest  $request  The address
     * @return JsonResponse The handle the code will be scoped to
     */
    public function start(EmailRequest $request): JsonResponse
    {
        $email = $request->email();

        $this->throttle->guess($request, 'register', $email, ceiling: false);
        // Counted whether or not a mail follows, or the first refusal would show which addresses are eligible.
        $mail = $this->throttle->mail($request, 'register', $email);

        $handle = Secret::make();
        defer(fn () => $this->codes->issueRegistration($email, $handle, $this->registration->allows($email), $this->registration->mayRegister($email) && $mail));

        return response()->json(['handle' => $handle]);
    }

    /**
     * Turns the code, with the handle it was asked for under, into a registration grant.
     *
     * @param  RegisterVerifyRequest  $request  The handle and the code
     * @return JsonResponse The grant
     */
    public function verify(RegisterVerifyRequest $request): JsonResponse
    {
        $handle = $request->string('handle')->toString();

        if ($this->codes->find('register', $handle) === null) {
            $this->throttle->failed($request, 'register-verify');
        }

        $grant = DB::transaction(function () use ($handle, $request): ?string {
            // Any insert that refers to an account asks for a share of the accounts table, so this says so first and waits, holding
            // nothing, for a console command that has the table; after the code's row is held it would be too late.
            DB::statement('LOCK TABLE accounts IN ROW SHARE MODE');

            $code = $this->codes->redeem('register', $handle, $request->string('code')->toString(), null);

            if ($code === null || ! $this->registration->mayRegister($code->email)) {
                return null;
            }

            return $this->grants->issue(Grants::REGISTER, ['email' => $code->email, 'google_sub' => $code->google_sub, 'github_id' => $code->github_id]);
        });

        return $grant === null
            ? throw new ApiException(403, 'invalid_code')
            : response()->json(['grant' => $grant, 'expires_in' => (int) config('rckeep.grant_ttl.register')]);
    }

    /**
     * Creates the account the grant was given for.
     *
     * @param  RegisterRequest  $request  The grant, slots, verifiers and the `phrase` item
     * @return JsonResponse The account id and its first session
     */
    public function store(RegisterRequest $request): JsonResponse
    {
        $created = $this->throttle->guarded($request, 'register-create', 'invalid_grant', fn () => $this->accounts->register($request->validated()));

        return response()->json(['account_id' => $created['account']->id, 'token' => $created['token']], 201);
    }
}
