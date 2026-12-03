<?php

namespace App\Models;

use Illuminate\Database\Eloquent\Concerns\HasUuids;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Support\Carbon;

/**
 * A proven Google or GitHub identity waiting to be opened: approved by another Mac, or by the account's words.
 *
 * @property string $id
 * @property string $secret_hash
 * @property string $account_id
 * @property string|null $google_sub
 * @property string|null $github_id
 * @property string $mac_name
 * @property string $state
 * @property string|null $ended_reason
 * @property string|null $ciphertext
 * @property string|null $proof_hash
 * @property bool $mismatch
 * @property int $tries
 * @property int|null $answered_by
 * @property string $seal
 * @property Carbon $expires_at
 * @property Carbon $created_at
 */
class GoogleChallenge extends Model
{
    use HasUuids;

    public const UPDATED_AT = null;

    protected $guarded = [];

    /**
     * Casts the dates and the flag.
     *
     * @return array<string, string>
     */
    protected function casts(): array
    {
        return ['expires_at' => 'datetime', 'mismatch' => 'boolean'];
    }
}
