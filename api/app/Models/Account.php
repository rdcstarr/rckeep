<?php

namespace App\Models;

use App\Exceptions\ApiException;
use App\Services\Revocations;
use App\Services\Throttle;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Database\Eloquent\Relations\HasMany;
use Laravel\Sanctum\HasApiTokens;

/**
 * An account: the email, the keys wrapped for each way in, and nothing the service can read.
 *
 * @property string $id
 * @property string $email
 * @property int|null $kdf_m
 * @property int|null $kdf_t
 * @property int|null $kdf_p
 * @property string|null $password_verifier
 * @property string|null $password_slot
 * @property string $recovery_verifier
 * @property string $recovery_slot
 * @property string|null $google_sub
 * @property string|null $github_id
 * @property string $nonce
 */
class Account extends Model
{
    use HasApiTokens;

    public $incrementing = false;

    protected $keyType = 'string';

    protected $guarded = [];

    /**
     * Makes sure an account takes its sessions and its mailed codes and grants with it, which no foreign key can do.
     */
    protected static function booted(): void
    {
        static::deleting(function (Account $account): void {
            app(Revocations::class)->endAll($account);
            app(Throttle::class)->forget($account);
        });
    }

    /**
     * Takes an account's row lock. Every path that makes a session, a reset grant or a Google link, and every revocation,
     * calls this first inside its transaction, so there is one lock order everywhere: the account, then the rest.
     *
     * @param  string  $id  The account's id
     * @return static|null The locked account, fresh from the database, or null when there is none
     */
    public static function locked(string $id): ?static
    {
        return static::query()->whereKey($id)->lockForUpdate()->first();
    }

    /**
     * Locks the account a signed-in Mac belongs to and checks, under the lock, that the Mac's session still exists.
     *
     * @param  Account  $caller  The account as authentication resolved it, with its current token
     * @return static The locked account, fresh from the database
     */
    public static function lockedBySession(Account $caller): static
    {
        $account = static::locked($caller->id);
        $session = $account?->tokens()->whereKey($caller->currentAccessToken()->getKey())->first();

        if (! $session instanceof Session || ! $session->isFor($account)) {
            throw new ApiException(401, 'unauthenticated');
        }

        return $account;
    }

    /**
     * Names what the account's hashes and slots are bound to. The id alone would not do: the Mac chooses it, so a row could be
     * deleted and another account registered in its place.
     *
     * @return string The id with the value the server made for this row
     */
    public function binding(): string
    {
        return "$this->id.$this->nonce";
    }

    /**
     * Tells whether the account can be opened with a password.
     *
     * @return bool True when a password verifier is set
     */
    public function hasPassword(): bool
    {
        return $this->password_verifier !== null;
    }

    /**
     * Starts a session for one Mac: a token with no expiry, of which only a hash is stored.
     *
     * @param  string  $name  The Mac's name, as it shows in the approval sheet
     * @return string The token, shown once
     */
    public function startSession(string $name): string
    {
        return $this->createToken($name)->plainTextToken;
    }

    /**
     * The account's encrypted items.
     *
     * @return HasMany<VaultItem, $this>
     */
    public function items(): HasMany
    {
        return $this->hasMany(VaultItem::class);
    }
}
