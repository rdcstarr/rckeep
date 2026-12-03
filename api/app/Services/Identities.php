<?php

namespace App\Services;

use App\Exceptions\ApiException;
use App\Models\Account;
use App\Support\Provider;
use App\Support\Secret;
use Closure;
use Illuminate\Database\UniqueConstraintViolationException;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\DB;

/**
 * What an identity a provider proved earns, and how one is connected to an account or disconnected: the same for every provider,
 * which only differ in how their code is redeemed.
 */
class Identities
{
    /**
     * Wires the pieces an identity needs.
     *
     * @param  Throttle  $throttle  The limits on guessing
     * @param  Verifiers  $verifiers  The check of the current password's key
     * @param  Approvals  $approvals  The challenges
     * @param  Registration  $registration  Who may register
     * @param  Grants  $grants  The single-use grants
     * @param  Codes  $codes  The mailed codes
     * @param  Revocations  $revocations  What a disconnection ends
     */
    public function __construct(
        private readonly Throttle $throttle,
        private readonly Verifiers $verifiers,
        private readonly Approvals $approvals,
        private readonly Registration $registration,
        private readonly Grants $grants,
        private readonly Codes $codes,
        private readonly Revocations $revocations,
    ) {}

    /**
     * Redeems the browser part's code and answers by who the identity is: a challenge, a registration grant, or a pending handle.
     *
     * @param  Request  $request  The request, for its address
     * @param  Provider  $provider  The provider the code is from
     * @param  Closure(): array{sub: string, email: string, authoritative: bool}  $redeem  Redeems the code at the provider
     * @param  string  $name  The new Mac's name
     * @return JsonResponse One of the three answers
     */
    public function signIn(Request $request, Provider $provider, Closure $redeem, string $name): JsonResponse
    {
        $this->throttle->guess($request, $provider->value);

        // The provider is asked before anything is locked: a slow answer must not hold an account's row.
        $identity = $redeem();
        $known = Account::query()->where($provider->column(), $identity['sub'])->first();

        if ($known !== null) {
            return response()->json(['status' => 'challenge'] + $this->approvals->open($known, $name, $provider));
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
                'grant' => $this->grants->issue(Grants::REGISTER, ['email' => $email, $provider->column() => $identity['sub']]),
                'email' => $email,
            ]);
        }

        // The provider does not vouch for this address, so a mailed code must. The answer is the same whether or not a mail went.
        $mail = $this->throttle->mail($request, 'register', $email);
        $handle = Secret::make();
        defer(fn () => $this->codes->issueRegistration($email, $handle, $this->registration->allows($email), $this->registration->mayRegister($email) && $mail, [$provider->column() => $identity['sub']]));

        return response()->json(['status' => 'pending', 'handle' => $handle, 'email' => $email]);
    }

    /**
     * Connects the identity the browser part proved to an account, if it is free. The provider is asked before the transaction, never inside it.
     *
     * @param  Account  $caller  The signed-in account, with its session
     * @param  string  $authKey  The key of the current password
     * @param  Provider  $provider  The provider the code is from
     * @param  Closure(): array{sub: string, email: string, authoritative: bool}  $redeem  Redeems the code at the provider
     */
    public function connect(Account $caller, string $authKey, Provider $provider, Closure $redeem): void
    {
        // Counted and checked first, so a wrong password never spends a code.
        $this->throttle->password($caller->id);
        $this->proven($caller, $authKey);

        $identity = $redeem();
        $column = $provider->column();

        try {
            DB::transaction(function () use ($caller, $authKey, $provider, $column, $identity): void {
                $account = Account::lockedBySession($caller);
                $this->proven($account, $authKey);

                if ($account->$column !== null) {
                    throw new ApiException(409, $provider->error('connected'));
                }

                $account->$column = $identity['sub'];
                $account->save();
            });
        } catch (UniqueConstraintViolationException) {
            throw new ApiException(409, $provider->error('in_use'));
        }
    }

    /**
     * Disconnects a provider and ends the challenges and approvals that were made through it, and only those.
     *
     * @param  Account  $caller  The signed-in account, with its session
     * @param  string  $authKey  The key of the current password
     * @param  Provider  $provider  The provider to disconnect
     */
    public function disconnect(Account $caller, string $authKey, Provider $provider): void
    {
        $this->throttle->password($caller->id);

        DB::transaction(function () use ($caller, $authKey, $provider): void {
            $account = Account::lockedBySession($caller);
            $this->proven($account, $authKey);
            $column = $provider->column();

            if ($account->$column === null) {
                throw new ApiException(409, $provider->error('not_connected'));
            }

            $account->$column = null;
            $account->save();
            $this->revocations->endChallenges($account, $provider);
        });
    }

    /**
     * Checks the current password's key; an account without a password is refused like a wrong one.
     *
     * @param  Account  $account  The account
     * @param  string  $authKey  The key the client sent
     */
    private function proven(Account $account, string $authKey): void
    {
        if (! $this->verifiers->password($account, $authKey)) {
            throw new ApiException(403, 'invalid_credentials');
        }
    }
}
