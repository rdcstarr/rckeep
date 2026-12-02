<?php

namespace Tests\Unit;

use App\Support\B64;
use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;

/**
 * Base64url without padding, in its one canonical spelling.
 */
class B64Test extends TestCase
{
    public function test_bytes_survive_a_round_trip_whatever_they_are(): void
    {
        foreach (['', "\0", "\xff\xfe\xfd", random_bytes(1), random_bytes(32), random_bytes(553)] as $raw) {
            $this->assertSame($raw, B64::decode(B64::encode($raw)));
        }
    }

    /**
     * Lists spellings that decode to bytes somewhere else but are not the one canonical spelling of them.
     *
     * @return array<string, array{0: string}> The text
     */
    public static function notCanonical(): array
    {
        return [
            'padding' => ['AA=='],
            'standard alphabet' => ['a+b/'],
            'trailing newline' => ["AAAA\n"],
            'whitespace inside' => ['AA AA'],
            'leftover bits in the last character' => ['AB'],
            'a character that is no letter of the alphabet' => ['AA!A'],
            'a single character, which is no whole byte' => ['A'],
            'non-ASCII' => ["AA\u{00E9}A"],
        ];
    }

    #[DataProvider('notCanonical')]
    public function test_anything_but_the_one_canonical_spelling_is_refused(string $text): void
    {
        $this->assertNull(B64::decode($text));
    }
}
