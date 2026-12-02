<?php

namespace App\Http\Controllers;

use App\Http\Requests\EmailRequest;
use App\Models\Account;
use App\Services\Throttle;
use Illuminate\Http\JsonResponse;

/**
 * Serves the key-derivation cost of an address. The salt is the Mac's to compute, so nothing here says whether there is an account.
 */
class ParamsController
{
    /**
     * Answers with the parameters.
     *
     * @param  EmailRequest  $request  The address asked about
     * @param  Throttle  $throttle  The limit on lookups
     * @return JsonResponse The Argon2id parameters
     */
    public function __invoke(EmailRequest $request, Throttle $throttle): JsonResponse
    {
        $email = $request->email();
        $throttle->guess($request, 'params', $email, ceiling: false);

        $account = Account::query()->where('email', $email)->first();
        $real = $account?->hasPassword() === true;

        return response()->json(['kdf' => [
            'm' => $real ? $account->kdf_m : config('rckeep.kdf.m'),
            't' => $real ? $account->kdf_t : config('rckeep.kdf.t'),
            'p' => $real ? $account->kdf_p : config('rckeep.kdf.p'),
        ]]);
    }
}
