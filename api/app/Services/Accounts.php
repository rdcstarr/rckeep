<?php

namespace App\Services;

use App\Exceptions\ApiException;
use App\Models\Account;
use App\Models\VaultItem;
use App\Support\Secret;
use App\Support\ServerKey;
use Illuminate\Database\UniqueConstraintViolationException;
use Illuminate\Support\Facades\DB;

/**
 * What changes an account's keys: creating it, and replacing its password.
 */
class Accounts
{
    /**
     * Wires the pieces an account change needs.
     *
     * @param  ServerKey  $server  The key wrapped slots rest under
     * @param  Verifiers  $verifiers  The keyed hashes of the secrets
     * @param  Grants  $grants  Single-use permissions
     * @param  Revocations  $revocations  Everything a change ends
     * @param  Registration  $registration  Whether an address may still register when its grant is spent
     * @param  Throttle  $throttle  The count of mails, which a new password starts again
     */
    public function __construct(
        private readonly ServerKey $server,
        private readonly Verifiers $verifiers,
        private readonly Grants $grants,
        private readonly Revocations $revocations,
        private readonly Registration $registration,
        private readonly Throttle $throttle,
    ) {}

    /**
     * Creates an account from a registration grant, its slots, verifiers and `phrase` item in one transaction.
     * A request repeated with the same account id and verifier succeeds again, for an answer that was lost.
     *
     * @param  array<string, mixed>  $data  The validated registration request
     * @return array{account: Account, token: string} The account and its first session
     */
    public function register(array $data): array
    {
        try {
            $created = DB::transaction(function () use ($data): ?array {
                // Everything that revokes takes the accounts before anything else, so a registration says first that it will write to them,
                // and waits here, holding nothing, for a command that has the table.
                DB::statement('LOCK TABLE accounts IN ROW EXCLUSIVE MODE');

                $grant = $this->grants->spend(Grants::REGISTER, $data['grant']);

                if ($grant === null) {
                    return null;
                }

                // The grant may be older than a change of the operator's mind about who may register.
                if (! $this->registration->allows((string) $grant->email)) {
                    throw new ApiException(403, 'registration_closed');
                }

                $provider = $grant->google_sub !== null || $grant->github_id !== null;

                if ($provider === isset($data['auth_key'])) {
                    throw new ApiException(422, 'validation_failed');
                }

                $account = new Account([
                    'id' => $data['account_id'], 'nonce' => Secret::make(), 'email' => $grant->email,
                    'google_sub' => $grant->google_sub, 'github_id' => $grant->github_id,
                ]);
                $account->recovery_verifier = $this->verifiers->make('recovery', $account->binding(), $data['rec_auth']);
                $account->recovery_slot = $this->seal($account, 'recovery', $data['recovery_slot']);

                if (! $provider) {
                    $this->fillPassword($account, $data);
                }

                $account->save();
                $this->grants->bind($grant, $account->id);

                VaultItem::query()->create([
                    'account_id' => $account->id,
                    'id' => $data['phrase_item']['id'],
                    'kind' => 'phrase',
                    'revision' => $data['phrase_item']['revision'],
                    'ciphertext' => $data['phrase_item']['ciphertext'],
                ]);

                return ['account' => $account, 'token' => $account->startSession($data['name'] ?? 'Mac')];
            });
        } catch (UniqueConstraintViolationException) {
            throw new ApiException(409, 'account_exists');
        }

        // A grant that was already spent is a repeated request, answered in a transaction of its own that locks the account first.
        return $created ?? DB::transaction(fn (): array => $this->repeat($data));
    }

    /**
     * Replaces the password of a locked account, disconnects Google and GitHub and ends every session and open attempt, in the caller's transaction.
     *
     * @param  Account  $account  The account, locked by the caller
     * @param  array<string, mixed>  $data  The validated request: kdf, auth_key, password_slot and the Mac's name
     * @return string The one session the account has afterwards
     */
    public function replacePassword(Account $account, array $data): string
    {
        // Whoever connected an identity knew the password that is being replaced. Where there was none, the identity is the owner's.
        if ($account->hasPassword()) {
            $account->google_sub = null;
            $account->github_id = null;
        }

        $this->fillPassword($account, $data);
        $account->save();

        $this->revocations->endAll($account);
        $this->throttle->forgetMails($account);

        return $account->startSession($data['name'] ?? 'Mac');
    }

    /**
     * Reads the password slot back.
     *
     * @param  Account  $account  An account with a password
     * @return string The wrapped key, base64url
     */
    public function passwordSlot(Account $account): string
    {
        return $this->server->open((string) $account->password_slot, $this->slot($account, 'password'));
    }

    /**
     * Reads the recovery slot back.
     *
     * @param  Account  $account  The account
     * @return string The wrapped key, base64url
     */
    public function recoverySlot(Account $account): string
    {
        return $this->server->open($account->recovery_slot, $this->slot($account, 'recovery'));
    }

    /**
     * Answers a registration repeated after its answer was lost: the same grant, account id and verifiers, within the grant's life.
     * The account is found from the grant, locked, and everything is read again under the lock before a session is made.
     *
     * @param  array<string, mixed>  $data  The validated registration request
     * @return array{account: Account, token: string} The existing account and a new session
     */
    private function repeat(array $data): array
    {
        $accountId = $this->grants->spentRegistration($data['grant'])?->account_id;
        $account = $accountId === null ? null : Account::locked($accountId);
        $grant = $account === null ? null : $this->grants->spentRegistration($data['grant']);

        $same = $account !== null
            && $grant !== null
            && $account->id === $data['account_id']
            && $this->verifiers->recovery($account, $data['rec_auth'])
            && (isset($data['auth_key']) ? $this->verifiers->password($account, $data['auth_key']) : ! $account->hasPassword());

        if (! $same) {
            throw new ApiException(403, 'invalid_grant');
        }

        return ['account' => $account, 'token' => $account->startSession($data['name'] ?? 'Mac')];
    }

    /**
     * Sets the password's pieces on an account.
     *
     * @param  Account  $account  The account
     * @param  array<string, mixed>  $data  The validated request: kdf, auth_key and password_slot
     */
    private function fillPassword(Account $account, array $data): void
    {
        $account->kdf_m = $data['kdf']['m'];
        $account->kdf_t = $data['kdf']['t'];
        $account->kdf_p = $data['kdf']['p'];
        $account->password_verifier = $this->verifiers->make('password', $account->binding(), $data['auth_key']);
        $account->password_slot = $this->seal($account, 'password', $data['password_slot']);
    }

    /**
     * Seals a wrapped key for the database, bound to its account and slot.
     *
     * @param  Account  $account  The account the slot belongs to
     * @param  string  $slot  `password` or `recovery`
     * @param  string  $wrapped  The wrapped key as the client sent it, base64url
     * @return string The sealed key
     */
    private function seal(Account $account, string $slot, string $wrapped): string
    {
        return $this->server->seal($wrapped, $this->slot($account, $slot));
    }

    /**
     * Names the one place a wrapped key opens in.
     *
     * @param  Account  $account  The account the slot belongs to
     * @param  string  $slot  `password` or `recovery`
     * @return string What the key is sealed for
     */
    private function slot(Account $account, string $slot): string
    {
        return "slot:{$account->binding()}:$slot";
    }
}
