<?php

namespace App\Support;

use RuntimeException;

/**
 * The one server key, and the separate keys derived from it for the pepper and the wrapped slots at rest.
 */
class ServerKey
{
    private const KEY_BYTES = 32;

    private readonly string $key;

    /**
     * @var array<string, string>
     */
    private array $derived = [];

    /**
     * Reads the server key.
     *
     * @param  string|null  $encoded  The key as base64 text, as `RCKEEP_SERVER_KEY` holds it
     */
    public function __construct(?string $encoded)
    {
        $raw = base64_decode((string) $encoded, true);

        if ($raw === false || strlen($raw) !== self::KEY_BYTES) {
            throw new RuntimeException('RCKEEP_SERVER_KEY must be 32 random bytes in base64.');
        }

        $this->key = $raw;
    }

    /**
     * Keys a hash of a secret with the pepper, so a database alone gives nothing to guess against.
     *
     * @param  string  $domain  What the hash is for, so a hash made for one use is never valid for another
     * @param  string  $data  The secret, or what stands for it
     * @return string The keyed hash as base64url
     */
    public function mac(string $domain, string $data): string
    {
        return B64::encode(hash_hmac('sha256', $domain."\0".$data, $this->derive('rckeep/pepper'), true));
    }

    /**
     * Keys a hash of several fields together, written so that they can only be read back one way: a field that holds a
     * separator, or none at all, is never taken for another.
     *
     * @param  string  $domain  What the hash is for
     * @param  array<array-key, mixed>  $fields  The fields, in order
     * @return string The keyed hash as base64url
     */
    public function macOf(string $domain, array $fields): string
    {
        return $this->mac($domain, json_encode(array_values($fields), JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE));
    }

    /**
     * Encrypts a wrapped key for the database, bound to the row it belongs to.
     *
     * @param  string  $plain  The wrapped key as the client sent it
     * @param  string  $context  Where it is stored, so a copy moved to another row does not open
     * @return string The sealed key as base64url
     */
    public function seal(string $plain, string $context): string
    {
        $nonce = random_bytes(SODIUM_CRYPTO_AEAD_XCHACHA20POLY1305_IETF_NPUBBYTES);
        $cipher = sodium_crypto_aead_xchacha20poly1305_ietf_encrypt($plain, $context, $nonce, $this->derive('rckeep/at-rest'));

        return B64::encode($nonce.$cipher);
    }

    /**
     * Decrypts a sealed key.
     *
     * @param  string  $sealed  What `seal` returned
     * @param  string  $context  The row it was sealed for
     * @return string The wrapped key as the client sent it
     */
    public function open(string $sealed, string $context): string
    {
        $raw = B64::decode($sealed) ?? '';
        $nonceLength = SODIUM_CRYPTO_AEAD_XCHACHA20POLY1305_IETF_NPUBBYTES;
        $plain = sodium_crypto_aead_xchacha20poly1305_ietf_decrypt(substr($raw, $nonceLength), $context, substr($raw, 0, $nonceLength), $this->derive('rckeep/at-rest'));

        if ($plain === false) {
            throw new RuntimeException('A sealed key did not open: the server key or the row is not the one it was sealed for.');
        }

        return $plain;
    }

    /**
     * Derives one purpose's key from the server key.
     *
     * @param  string  $label  The purpose, which keeps the derived keys apart
     * @return string 32 bytes
     */
    private function derive(string $label): string
    {
        return $this->derived[$label] ??= hash_hkdf('sha256', $this->key, self::KEY_BYTES, $label);
    }
}
