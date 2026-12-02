<?php

namespace Tests\Support;

use App\Support\ServerKey;

/**
 * A server key that counts the hashing work asked of it, to show that some answers cost as much as others.
 */
class CountingServerKey extends ServerKey
{
    public int $macs = 0;

    public int $codeMacs = 0;

    public int $verifierMacs = 0;

    /**
     * Counts a keyed hash, then makes it.
     *
     * @param  string  $domain  What the hash is for
     * @param  string  $data  The secret
     * @return string The keyed hash
     */
    public function mac(string $domain, string $data): string
    {
        $this->macs++;

        if ($domain === 'code') {
            $this->codeMacs++;
        }

        if (str_starts_with($domain, 'verifier:')) {
            $this->verifierMacs++;
        }

        return parent::mac($domain, $data);
    }
}
