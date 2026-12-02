<?php

namespace App\Http\Controllers;

use App\Exceptions\ApiException;
use App\Http\Requests\PasswordRequest;
use App\Models\Account;
use App\Services\Accounts;
use App\Services\Grants;
use App\Services\Throttle;
use App\Services\Verifiers;
use Illuminate\Http\JsonResponse;
use Illuminate\Support\Facades\DB;

/**
 * Changes or sets the password, all of it in one transaction that takes the account's row lock first.
 */
class PasswordController
{
    /**
     * Wires the pieces a password change needs.
     *
     * @param  Throttle  $throttle  The limits on guessing
     * @param  Verifiers  $verifiers  The check of the current password's key
     * @param  Grants  $grants  The single-use grants
     * @param  Accounts  $accounts  The change itself
     */
    public function __construct(
        private readonly Throttle $throttle,
        private readonly Verifiers $verifiers,
        private readonly Grants $grants,
        private readonly Accounts $accounts,
    ) {}

    /**
     * Replaces the password for a recovery grant, or for a session that proves the current one.
     *
     * @param  PasswordRequest  $request  The new parameters, key and slot, and the grant or the current key
     * @return JsonResponse The account's one session afterwards
     */
    public function update(PasswordRequest $request): JsonResponse
    {
        $data = $request->validated();

        $token = $request->filled('grant')
            ? $this->throttle->guarded($request, 'password', 'invalid_grant', fn () => $this->withGrant($data))
            : $this->withSession($request, $data);

        return response()->json(['token' => $token]);
    }

    /**
     * Changes the password of the account a recovery grant was given for.
     *
     * @param  array<string, mixed>  $data  The validated request
     * @return string The new session
     */
    private function withGrant(array $data): string
    {
        $owner = $this->grants->owner(Grants::RESET, $data['grant']) ?? throw new ApiException(403, 'invalid_grant');

        return DB::transaction(function () use ($owner, $data): string {
            $account = Account::locked($owner) ?? throw new ApiException(403, 'invalid_grant');
            $this->grants->spend(Grants::RESET, $data['grant']) ?? throw new ApiException(403, 'invalid_grant');

            return $this->accounts->replacePassword($account, $data);
        });
    }

    /**
     * Changes the password of a signed-in account that proves the current one; what others did from this address does not count.
     *
     * @param  PasswordRequest  $request  The request, for its session
     * @param  array<string, mixed>  $data  The validated request
     * @return string The new session
     */
    private function withSession(PasswordRequest $request, array $data): string
    {
        /** @var Account|null $caller */
        $caller = $request->user('sanctum');

        if ($caller === null) {
            throw new ApiException(401, 'unauthenticated');
        }

        $this->throttle->password($caller->id);

        return DB::transaction(function () use ($caller, $request, $data): string {
            $account = Account::lockedBySession($caller);

            if (! $this->verifiers->password($account, (string) $request->input('current_auth_key'))) {
                throw new ApiException(403, 'invalid_credentials');
            }

            return $this->accounts->replacePassword($account, $data);
        });
    }
}
