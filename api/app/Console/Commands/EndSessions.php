<?php

namespace App\Console\Commands;

use App\Exceptions\AccountsBusy;
use App\Models\Account;
use App\Services\Revocations;
use App\Support\Email;
use Illuminate\Console\Command;
use Illuminate\Support\Facades\DB;

/**
 * Ends the sessions and open attempts of one account, or of every account.
 */
class EndSessions extends Command
{
    protected $signature = 'account:end-sessions {email? : One account\'s address; every account when left out}';

    protected $description = 'End sessions, challenges, approvals, codes and grants of one account or of all';

    /**
     * Ends them.
     *
     * @param  Revocations  $revocations  Everything an end touches
     * @return int The exit code
     */
    public function handle(Revocations $revocations): int
    {
        if ($this->argument('email') === null) {
            // One transaction that holds the accounts' table, so an account being registered is waited for and its session ended too.
            try {
                DB::transaction(fn () => $revocations->endEverything());
            } catch (AccountsBusy $e) {
                $this->error($e->getMessage());

                return self::FAILURE;
            }

            $this->info('Every session and open attempt ended.');

            return self::SUCCESS;
        }

        $account = Account::query()->where('email', Email::normalize((string) $this->argument('email')) ?? '')->first();

        if ($account === null) {
            $this->error('No account has that address.');

            return self::FAILURE;
        }

        DB::transaction(function () use ($account, $revocations): void {
            $locked = Account::locked($account->id);

            if ($locked !== null) {
                $revocations->endAll($locked);
            }
        });
        $this->info('Ended.');

        return self::SUCCESS;
    }
}
