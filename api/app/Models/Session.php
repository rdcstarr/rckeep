<?php

namespace App\Models;

use App\Support\ServerKey;
use Illuminate\Support\Carbon;
use Laravel\Sanctum\PersonalAccessToken;

/**
 * One Mac's session, sealed with the server key so that a row written or changed by hand is none.
 *
 * @property int $id
 * @property string $tokenable_type
 * @property string $tokenable_id
 * @property Account|null $tokenable
 * @property string $token
 * @property string $seal
 * @property Carbon|null $last_used_at
 * @property Carbon $created_at
 */
class Session extends PersonalAccessToken
{
    protected $table = 'personal_access_tokens';

    /**
     * Seals every session as it is made.
     */
    protected static function booted(): void
    {
        static::creating(function (Session $session): void {
            $session->seal = $session->sealFor(Account::query()->findOrFail($session->tokenable_id));
        });
    }

    /**
     * Finds the session of a token: one the service made, for the account it is now for, and used within its time.
     *
     * @param  string  $token  What the Mac sent
     * @return static|null The session, or null when there is none
     */
    public static function findToken($token): ?static
    {
        $session = parent::findToken($token);

        return $session instanceof static && $session->isFor($session->tokenable) && ! $session->idle() ? $session : null;
    }

    /**
     * Tells whether the session was made by the service for an account, as the account stands.
     *
     * @param  Account|null  $account  The account its row names, if there is one
     * @return bool True when its seal says so
     */
    public function isFor(?Account $account): bool
    {
        return $account !== null && hash_equals($this->sealFor($account), $this->seal);
    }

    /**
     * Tells whether nothing used the session for as long as one lives unused.
     *
     * @return bool True when it has ended
     */
    private function idle(): bool
    {
        return ($this->last_used_at ?? $this->created_at)->lt(now()->subDays((int) config('rckeep.session_idle_days')));
    }

    /**
     * Makes the seal of what the session holds. Its id is not part of it: the token's hash already names one row only.
     *
     * @param  Account  $account  The account it is for
     * @return string The keyed hash
     */
    private function sealFor(Account $account): string
    {
        return app(ServerKey::class)->macOf('session-seal', [$this->token, $this->tokenable_type, $account->binding()]);
    }
}
