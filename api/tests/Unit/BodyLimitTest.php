<?php

namespace Tests\Unit;

use App\Support\B64;
use App\Support\BodyLimit;
use PHPUnit\Framework\TestCase;

/**
 * What a body may weigh and hold before anything parses it.
 */
class BodyLimitTest extends TestCase
{
    public function test_the_largest_legitimate_bodies_pass(): void
    {
        $b64 = fn (int $bytes) => B64::encode(str_repeat("\xff", $bytes));
        $register = json_encode([
            'grant' => $b64(32), 'account_id' => str_repeat('a', 36), 'name' => str_repeat(':', 100), 'auth_key' => $b64(32), 'password_slot' => $b64(512),
            'rec_auth' => $b64(32), 'recovery_slot' => $b64(512), 'kdf' => ['m' => 262144, 't' => 3, 'p' => 4],
            'phrase_item' => ['id' => str_repeat('a', 36), 'revision' => 9007199254740991, 'ciphertext' => $b64(65536)],
        ]);

        $this->assertFalse(BodyLimit::exceeded((string) $register));
        $this->assertFalse(BodyLimit::exceeded((string) json_encode(['kind' => 'storage', 'revision' => 9007199254740991, 'deleted' => false, 'ciphertext' => $b64(65536)], JSON_PRETTY_PRINT)));
        $this->assertFalse(BodyLimit::exceeded(''));
    }

    public function test_one_byte_more_than_the_limit_is_refused(): void
    {
        $this->assertFalse(BodyLimit::exceeded(str_repeat('a', BodyLimit::BYTES)));
        $this->assertTrue(BodyLimit::exceeded(str_repeat('a', BodyLimit::BYTES + 1)));
    }

    public function test_a_body_with_more_members_than_any_legitimate_one_is_refused(): void
    {
        $body = fn (int $members) => '{'.implode(',', array_map(fn (int $i) => '"'.($i * 65536).'":0', range(1, $members))).'}';

        $this->assertFalse(BodyLimit::exceeded($body(1000)));
        $this->assertTrue(BodyLimit::exceeded($body(1001)));
    }
}
