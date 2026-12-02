<?php

namespace App\Models;

use Illuminate\Database\Eloquent\Model;

/**
 * One encrypted item of an account: a storage, or the account's words.
 *
 * @property string $account_id
 * @property string $id
 * @property string $kind
 * @property int $revision
 * @property bool $deleted
 * @property string $ciphertext
 */
class VaultItem extends Model
{
    public $incrementing = false;

    protected $guarded = [];

    /**
     * Casts the flag.
     *
     * @return array<string, string>
     */
    protected function casts(): array
    {
        return ['deleted' => 'boolean', 'revision' => 'integer'];
    }

    /**
     * Writes the item the way every endpoint shows it.
     *
     * @return array<string, mixed> The item's members as the contract has them
     */
    public function toWire(): array
    {
        return [
            'id' => $this->id,
            'kind' => $this->kind,
            'revision' => $this->revision,
            'deleted' => $this->deleted,
            'ciphertext' => $this->ciphertext,
        ];
    }
}
