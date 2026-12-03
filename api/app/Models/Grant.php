<?php

namespace App\Models;

use Illuminate\Database\Eloquent\Model;
use Illuminate\Support\Carbon;

/**
 * A single-use permission, to register an address or to reset one account's password.
 *
 * @property int $id
 * @property string $kind
 * @property string|null $email
 * @property string $secret_hash
 * @property string $seal
 * @property string|null $google_sub
 * @property string|null $github_id
 * @property string|null $account_id
 * @property Carbon $expires_at
 * @property Carbon|null $used_at
 */
class Grant extends Model
{
    public const UPDATED_AT = null;

    protected $guarded = [];

    /**
     * Casts the dates.
     *
     * @return array<string, string>
     */
    protected function casts(): array
    {
        return ['expires_at' => 'datetime', 'used_at' => 'datetime'];
    }
}
