<?php

namespace App\Console\Commands;

use App\Models\Account;
use App\Support\Email;
use Illuminate\Console\Command;
use Illuminate\Support\Facades\DB;

/**
 * Deletes an account with everything the service holds for it.
 */
class DeleteAccount extends Command
{
    protected $signature = 'account:delete {email : The account\'s address} {--force : Do not ask}';

    protected $description = 'Delete an account and everything the service holds for it';

    /**
     * Deletes the account, its sessions, items and open attempts.
     *
     * @return int The exit code
     */
    public function handle(): int
    {
        $account = Account::query()->where('email', Email::normalize((string) $this->argument('email')) ?? '')->first();

        if ($account === null) {
            $this->error('No account has that address.');

            return self::FAILURE;
        }

        if (! $this->option('force') && ! $this->confirm("Delete the account of {$account->email} and everything held for it?")) {
            return self::FAILURE;
        }

        DB::transaction(fn () => Account::locked($account->id)?->delete());
        $this->info('Deleted.');

        return self::SUCCESS;
    }
}
