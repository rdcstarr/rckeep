<?php

namespace Tests\Unit;

use App\Support\Email;
use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;

/**
 * The one spelling of an address.
 */
class EmailTest extends TestCase
{
    public function test_composed_and_decomposed_unicode_are_the_same_address(): void
    {
        $this->assertSame("jos\u{00E9}@example.test", Email::normalize("jose\u{0301}@example.test"));
        $this->assertSame(Email::normalize("jos\u{00E9}@example.test"), Email::normalize("jose\u{0301}@example.test"));
    }

    public function test_the_spellings_the_app_takes_for_one_address_are_one_here_too(): void
    {
        // The app computes a password's salt from the address: the two lists of what is the same address must not part.
        $vectors = json_decode((string) file_get_contents(__DIR__.'/../vectors/emails.json'), true, flags: JSON_THROW_ON_ERROR);

        foreach ($vectors as ['typed' => $typed, 'canonical' => $canonical]) {
            $this->assertSame($canonical, Email::normalize($typed), $typed);
            $this->assertSame($canonical, Email::normalize($canonical), $typed);
        }
    }

    public function test_case_and_the_domain_spelling_do_not_matter(): void
    {
        $this->assertSame('a@xn--mnchen-3ya.example', Email::normalize("A@M\u{00DC}NCHEN.Example"));
        $this->assertSame('a@xn--mnchen-3ya.example', Email::normalize("a@mu\u{0308}nchen.example"));
        $this->assertSame('a@xn--mnchen-3ya.example', Email::normalize('A@XN--MNCHEN-3YA.EXAMPLE'));
    }

    /**
     * @return array<string, array{0: string}> Domains the IDNA rules refuse and a naive conversion would let through
     */
    public static function refusedDomains(): array
    {
        return [
            'right-to-left letter after a left-to-right one (BiDi)' => ["a@a\u{05D0}.example"],
            'zero-width joiner with nothing to join (context J)' => ["a@a\u{200D}b.example"],
            'zero-width non-joiner between latin letters (context J)' => ["a@a\u{200C}b.example"],
        ];
    }

    #[DataProvider('refusedDomains')]
    public function test_a_domain_that_breaks_the_idna_rules_is_refused(string $address): void
    {
        $this->assertNull(Email::normalize($address));
    }

    public function test_what_the_mailer_would_refuse_is_refused(): void
    {
        foreach (['a@', '@a.test', 'a b@example.test', 'a@b@c.test', 'a@example..test', ''] as $address) {
            $this->assertNull(Email::normalize($address), $address);
        }
    }

    public function test_invisible_formatting_in_the_local_part_is_refused(): void
    {
        $language = mb_language();

        // The mailer's own check decodes by PHP's language and lets some of these through under another than the default.
        try {
            foreach (['neutral', 'Korean', 'Japanese', 'Russian'] as $other) {
                mb_language($other);

                foreach (['a%sb@example.test', 'a%s@example.test', '"a%sb"@example.test'] as $address) {
                    foreach (["\u{AD}", "\u{70F}", "\u{200B}", "\u{200C}", "\u{200D}", "\u{202E}", "\u{2060}", "\u{2061}"] as $invisible) {
                        $this->assertNull(Email::normalize(sprintf($address, $invisible)), $other.' '.bin2hex($invisible).' in '.$address);
                    }
                }
            }
        } finally {
            mb_language($language);
        }
    }

    public function test_an_address_longer_than_any_can_be_is_refused_before_it_is_interpreted(): void
    {
        $marks = 'a'.str_repeat("\u{0301}", 31_000).str_repeat("\u{0323}", 31_000).'@example.test';
        $start = hrtime(true);

        $this->assertNull(Email::normalize($marks));

        // Composing these marks takes about a second; refusing them by their length takes none.
        $this->assertLessThan(0.1, (hrtime(true) - $start) / 1e9);
    }

    public function test_the_longest_address_is_accepted_however_many_bytes_its_spelling_took(): void
    {
        $longest = str_repeat('a', 64).'@'.str_repeat(str_repeat('b', 60).'.', 3).'test';

        $this->assertSame($longest, Email::normalize($longest));
        // Decomposed, every letter of the name is three bytes before it is composed into two.
        $this->assertSame(str_repeat("\u{00E9}", 32).'@example.test', Email::normalize(str_repeat("e\u{0301}", 32).'@example.test'));
        $this->assertNull(Email::normalize(str_repeat('a', 65).'@example.test'));
    }

    /**
     * @return array<string, array{0: string}> Other ways of writing a mailbox, or of naming a machine, that the mailer would take
     */
    public static function otherSpellings(): array
    {
        return [
            'quoted' => ['"victim"@example.test'],
            'escaped in quotes' => ['"v\\ictim"@example.test'],
            'quoted space' => ['"a b"@example.test'],
            'comment in the name' => ['victim(1)@example.test'],
            'comment in the domain' => ['victim@example(1).test'],
            'IPv4 literal' => ['user@[10.0.0.5]'],
            'IPv6 literal' => ['user@[ipv6:fe80::1]'],
            'no dot' => ['root@localhost'],
            'underscore in the domain' => ['a@my_host.example'],
            'hyphen at the start of a label' => ['a@-host.example'],
            'all digits at the end' => ['a@10.0.0.5'],
            'trailing dot in the domain' => ['a@example.test.'],
            'leading dot' => ['.a@example.test'],
            'two dots' => ['a..b@example.test'],
            'trailing dot in the name' => ['a.@example.test'],
            'angle brackets' => ['<a>@example.test'],
            'list' => ['a,b@example.test'],
            'route' => ['@x.test:a@example.test'],
            'colon in the name' => ['a:b@example.test'],
            'full-width at sign' => ["a\u{FF20}b@example.test"],
        ];
    }

    #[DataProvider('otherSpellings')]
    public function test_an_address_is_a_plain_name_and_a_dotted_domain_name(string $address): void
    {
        $this->assertNull(Email::normalize($address));
    }

    public function test_plain_names_are_accepted(): void
    {
        foreach (['a.b+c@example.test', "o'brien@example.test", 'a_b-c=d@sub.example.test', "jos\u{E9}@example.test", 'x@xn--p1ai.xn--p1ai'] as $address) {
            $this->assertSame($address, Email::normalize($address));
        }
    }

    public function test_the_variants_of_one_mailbox_count_as_one(): void
    {
        foreach (['victim@gmail.com', 'victim+1@gmail.com', 'v.ic.tim@gmail.com', 'v.ictim+x+y@googlemail.com'] as $address) {
            $this->assertSame('victim@gmail.com', Email::mailbox($address));
        }

        $this->assertSame('a.b@example.test', Email::mailbox('a.b+tag@example.test'));
        $this->assertNotSame(Email::mailbox('ab@example.test'), Email::mailbox('a.b@example.test'));
        // A name that is only a tag stays what it is.
        $this->assertSame('+a@example.test', Email::mailbox('+a@example.test'));
    }
}
