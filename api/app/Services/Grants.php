<?php

namespace App\Services;

use App\Models\Account;
use App\Models\Grant;
use App\Support\Secret;
use App\Support\ServerKey;
use DateTimeInterface;
use Illuminate\Database\Eloquent\Builder;

/**
 * Single-use, short-lived permissions: to register an address, or to reset one account's password.
 */
class Grants
{
    public const REGISTER = 'register';

    public const RESET = 'reset';

    /**
     * Wires the server key the seals are made with.
     *
     * @param  ServerKey  $server  The pepper's owner
     */
    public function __construct(private readonly ServerKey $server) {}

    /**
     * Makes a grant and returns the secret the Mac holds; only keyed hashes of it are stored.
     *
     * @param  string  $kind  REGISTER or RESET
     * @param  array<string, string|null>  $holds  What the grant holds server-side: email, google_sub, github_id or account_id
     * @return string The secret for the Mac
     */
    public function issue(string $kind, array $holds): string
    {
        // Expired grants go when the next one is made; there is no scheduler.
        Grant::query()->where('expires_at', '<', now())->delete();

        $secret = Secret::make();
        $fields = [
            'kind' => $kind,
            'secret_hash' => Secret::hash('grant', $secret),
            'expires_at' => now()->addSeconds((int) config("rckeep.grant_ttl.$kind")),
        ] + $holds;

        Grant::query()->create($fields + ['seal' => $this->seal($fields)]);

        return $secret;
    }

    /**
     * Finds whose a live reset grant is, without locking, so the caller can lock the account first.
     *
     * @param  string  $kind  REGISTER or RESET
     * @param  string  $secret  What the Mac sent
     * @return string|null The account's id, or null when there is no such live grant
     */
    public function owner(string $kind, string $secret): ?string
    {
        $grant = $this->find($kind, $secret, spent: false)->first();

        return $grant !== null && $this->sealed($grant) ? $grant->account_id : null;
    }

    /**
     * Spends a grant: live, unused and still what it was made as, or null. Call it first inside the transaction that does the
     * grant's work, so the row lock holds every competitor until that transaction ends.
     *
     * @param  string  $kind  REGISTER or RESET
     * @param  string  $secret  What the Mac sent
     * @return Grant|null The spent grant, or null when there is no such live one
     */
    public function spend(string $kind, string $secret): ?Grant
    {
        $grant = $this->find($kind, $secret, spent: false)->lockForUpdate()->first();

        if ($grant === null || ! $this->sealed($grant)) {
            return null;
        }

        $grant->update(['used_at' => now()]);

        return $grant;
    }

    /**
     * Finds a registration grant that was already spent and is still within its life, for a repeated request.
     *
     * @param  string  $secret  What the Mac sent
     * @return Grant|null The spent grant, or null
     */
    public function spentRegistration(string $secret): ?Grant
    {
        $grant = $this->find(self::REGISTER, $secret, spent: true)->first();

        return $grant !== null && $this->sealed($grant) ? $grant : null;
    }

    /**
     * Records which account a registration grant created, and seals that too.
     *
     * @param  Grant  $grant  The spent grant
     * @param  string  $accountId  The account it created
     */
    public function bind(Grant $grant, string $accountId): void
    {
        $grant->account_id = $accountId;
        $grant->seal = $this->seal($grant->getAttributes());
        $grant->save();
    }

    /**
     * Starts a search for the live grants of a kind that a secret names.
     *
     * @param  string  $kind  REGISTER or RESET
     * @param  string  $secret  What the Mac sent
     * @param  bool  $spent  Whether to look for spent grants or unused ones
     * @return Builder<Grant> The search
     */
    private function find(string $kind, string $secret, bool $spent): Builder
    {
        return Grant::query()
            ->where('kind', $kind)
            ->where('secret_hash', Secret::hash('grant', $secret))
            ->when($spent, fn ($q) => $q->whereNotNull('used_at'), fn ($q) => $q->whereNull('used_at'))
            ->where('expires_at', '>', now());
    }

    /**
     * Tells whether a grant is still what the service made: its seal covers its kind, secret, account, address, identity and expiry.
     *
     * @param  Grant  $grant  A grant row
     * @return bool True when the seal matches
     */
    private function sealed(Grant $grant): bool
    {
        return hash_equals($this->seal($grant->getAttributes()), (string) $grant->seal);
    }

    /**
     * Makes the seal of a grant's fields.
     *
     * @param  array<string, mixed>  $fields  kind, secret_hash, expires_at and whichever of account_id, email, google_sub and github_id it holds
     * @return string The keyed hash
     */
    private function seal(array $fields): string
    {
        $expires = $fields['expires_at'] instanceof DateTimeInterface ? $fields['expires_at']->getTimestamp() : strtotime((string) $fields['expires_at'].' UTC');

        // The account's row as it stands, not its id alone, which another account registered in its place would have.
        $account = isset($fields['account_id']) ? Account::query()->whereKey($fields['account_id'])->first()?->binding() : null;

        $sealed = [$fields['kind'], $fields['secret_hash'], $fields['account_id'] ?? null, $account, $fields['google_sub'] ?? null, $fields['email'] ?? null, $expires];

        // Added only when set, so a grant for a Google identity is sealed as it always was.
        if (isset($fields['github_id'])) {
            $sealed[] = $fields['github_id'];
        }

        return $this->server->macOf('grant-seal', $sealed);
    }
}
