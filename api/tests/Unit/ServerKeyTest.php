<?php

namespace Tests\Unit;

use App\Support\ServerKey;
use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;
use ReflectionMethod;
use RuntimeException;

/**
 * The one server key and what is derived from it.
 */
class ServerKeyTest extends TestCase
{
    /**
     * Makes a server key of fixed bytes.
     *
     * @return ServerKey The key
     */
    private function key(): ServerKey
    {
        return new ServerKey(base64_encode(str_repeat('k', 32)));
    }

    public function test_a_key_that_is_not_32_bytes_of_base64_is_refused(): void
    {
        $this->expectException(RuntimeException::class);

        new ServerKey(base64_encode('too short'));
    }

    public function test_a_missing_key_is_refused(): void
    {
        $this->expectException(RuntimeException::class);

        new ServerKey(null);
    }

    public function test_a_mac_is_bound_to_its_domain(): void
    {
        $this->assertNotSame($this->key()->mac('code', 'same'), $this->key()->mac('verifier', 'same'));
    }

    public function test_a_sealed_value_opens_only_for_its_own_row(): void
    {
        $key = $this->key();
        $sealed = $key->seal('wrapped', 'slot:1:password');

        $this->expectException(RuntimeException::class);

        $key->open($sealed, 'slot:2:password');
    }

    public function test_a_sealed_value_does_not_open_under_another_server_key(): void
    {
        $sealed = $this->key()->seal('wrapped', 'row');

        $this->expectException(RuntimeException::class);

        (new ServerKey(base64_encode(str_repeat('j', 32))))->open($sealed, 'row');
    }

    /**
     * Lists the derived keys of the key of 32 `k` bytes, computed independently with HKDF-SHA256 (RFC 5869, no salt).
     *
     * @return array<string, array{0: string, 1: string}> The label and the key as hexadecimal
     */
    public static function derivedKeys(): array
    {
        return [
            'pepper' => ['rckeep/pepper', 'bacd1a8c630f0286ae251046b7e88495c85080ee37fe5dffe7dd476b6d9707d3'],
            'at rest' => ['rckeep/at-rest', '255908d3ce9fe801ec615c4a2b3b42fb18e49b0e30cfc4707a007d7bae0ffa54'],
        ];
    }

    #[DataProvider('derivedKeys')]
    public function test_each_derived_key_is_the_hkdf_of_the_server_key_under_its_own_label(string $label, string $hex): void
    {
        $derive = new ReflectionMethod(ServerKey::class, 'derive');

        $this->assertSame($hex, bin2hex($derive->invoke($this->key(), $label)));
    }

    public function test_the_derived_keys_are_all_different(): void
    {
        $derive = new ReflectionMethod(ServerKey::class, 'derive');
        $keys = array_map(fn (array $case) => $derive->invoke($this->key(), $case[0]), self::derivedKeys());

        $this->assertCount(2, array_unique($keys));
    }

    public function test_the_keyed_hash_matches_a_value_computed_independently(): void
    {
        $this->assertSame('Q-nofvt_7A0dmRHDIIXOT9CTX6QNJ-7DxmcmfGcENlk', $this->key()->mac('verifier:password:acct', 'secret'));
    }

    public function test_another_server_key_changes_every_derived_key_and_every_output(): void
    {
        $other = new ServerKey(base64_encode(str_repeat('j', 32)));
        $derive = new ReflectionMethod(ServerKey::class, 'derive');

        foreach (self::derivedKeys() as [$label]) {
            $this->assertNotSame($derive->invoke($this->key(), $label), $derive->invoke($other, $label));
        }
        $this->assertSame('14hZUMPXuL-0HKv77LDXd5QKcS46v4MYHalJ7i51QpQ', $other->mac('verifier:password:acct', 'secret'));
    }
}
