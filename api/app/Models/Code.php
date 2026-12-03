<?php

namespace App\Models;

use Illuminate\Database\Eloquent\Model;
use Illuminate\Support\Carbon;

/**
 * A code mailed to an address for one purpose.
 *
 * @property int $id
 * @property string $purpose
 * @property string $email
 * @property string|null $account_id
 * @property string|null $google_sub
 * @property string|null $github_id
 * @property string $handle_hash
 * @property string $code_hash
 * @property int $attempts
 * @property Carbon $expires_at
 */
class Code extends Model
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
