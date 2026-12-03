<?php

namespace App\Services;

use App\Exceptions\AccountsBusy;
use App\Models\Account;
use App\Models\Code;
use App\Models\GoogleChallenge;
use App\Models\Grant;
use App\Support\Provider;
use Illuminate\Database\QueryException;
use Illuminate\Support\Facades\DB;
use Laravel\Sanctum\PersonalAccessToken;

/**
 * Every way of ending what an account has open lives here, so none can forget a part.
 */
class Revocations
{
    /**
     * Ends sessions, and with them everything unused that could still lead to a new one.
     *
     * @param  Account  $account  Whose sessions end
     */
    public function endAll(Account $account): void
    {
        $account->tokens()->delete();

        $this->endPending($account);
    }

    /**
     * Ends every session but one, and the challenges a session could have approved.
     *
     * @param  Account  $account  Whose sessions end
     * @param  int  $session  The session that stays
     */
    public function endOthers(Account $account, int $session): void
    {
        $account->tokens()->whereKeyNot($session)->delete();

        $this->endChallenges($account);
    }

    /**
     * Ends every unused code, grant, challenge and approval of an account.
     *
     * @param  Account  $account  Whose open attempts end
     */
    public function endPending(Account $account): void
    {
        Code::query()->where('account_id', $account->id)->orWhere('email', $account->email)->delete();
        Grant::query()->where('account_id', $account->id)->orWhere('email', $account->email)->delete();

        $this->endChallenges($account);
    }

    /**
     * Ends the challenges and approvals of an account: those of one provider, as when it is disconnected, or all of them.
     *
     * @param  Account  $account  Whose attempts end
     * @param  Provider|null  $provider  The provider whose challenges end; null for every provider's
     */
    public function endChallenges(Account $account, ?Provider $provider = null): void
    {
        $challenges = GoogleChallenge::query()->where('account_id', $account->id);

        if ($provider !== null) {
            $challenges->whereNotNull($provider->column());
        }

        $challenges->delete();
    }

    /**
     * Ends every session and every open attempt of every account, as after restoring a database from a backup.
     */
    public function endEverything(): void
    {
        // A console command may wait for a registration or a request that is slow, but not for ever: it gives up, and changes nothing.
        DB::statement('SET LOCAL lock_timeout = '.(int) config('rckeep.console_lock_timeout').'000');

        // An account being registered holds a row lock on the table until it commits; waiting for it means its session is seen and ended.
        try {
            DB::statement('LOCK TABLE accounts IN EXCLUSIVE MODE');
        } catch (QueryException $e) {
            // 55P03 is the timeout; anything else is a failure to be seen as one.
            if ((string) $e->getCode() !== '55P03') {
                throw $e;
            }

            throw new AccountsBusy('The accounts could not be locked within '.(int) config('rckeep.console_lock_timeout').' seconds: a registration or a request is holding them. Nothing was ended; run the command again.', previous: $e);
        }

        PersonalAccessToken::query()->delete();
        Code::query()->delete();
        Grant::query()->delete();
        GoogleChallenge::query()->delete();
    }
}
