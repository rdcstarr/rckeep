<?php

namespace App\Support;

use Normalizer;
use Symfony\Component\Mime\Address;
use Symfony\Component\Mime\Exception\RfcComplianceException;

/**
 * The one spelling of an address: composed Unicode, lower case and an ASCII domain, so every lookup, limit and mail agrees.
 */
final class Email
{
    // More than any address takes before it is composed, and little enough that composing it costs nothing.
    private const RAW_BYTES = 1024;

    // A name of letters, digits and RFC 5322's atom characters: quotes, comments and escapes would spell one mailbox in many ways.
    private const LOCAL = '/^[\p{L}\p{M}\p{N}!#$%&\'*+\/=?^_`{|}~-]+(?:\.[\p{L}\p{M}\p{N}!#$%&\'*+\/=?^_`{|}~-]+)*$/Du';

    // A host name with a dot whose last label is not a number, which an IP address has.
    private const DOMAIN = '/^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+(?!\d+$)[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/D';

    /**
     * Normalises an address, or refuses it.
     *
     * @param  string  $raw  What a client or Google sent
     * @return string|null The address in its one spelling, or null when the mailer would refuse it
     */
    public static function normalize(string $raw): ?string
    {
        // Composing costs the square of the length, so the length comes first.
        if (strlen($raw) > self::RAW_BYTES || ! mb_check_encoding($raw, 'UTF-8')) {
            return null;
        }

        // What may not be in an address, a space or a formatting character for one, is refused by the name's pattern and by IDNA,
        // which knows where in a domain a joiner is legitimate.
        $composed = Normalizer::normalize(trim($raw), Normalizer::FORM_C);
        $at = $composed === false ? false : strrpos($composed, '@');

        if ($composed === false || $at === false) {
            return null;
        }

        // Small letters may compose where the capitals did not.
        $local = (string) Normalizer::normalize(mb_strtolower(substr($composed, 0, $at)), Normalizer::FORM_C);
        // Not lower-cased here: IDNA folds case itself, and a capital sigma at the end of a word otherwise.
        $host = substr($composed, $at + 1);
        $domain = $host === '' ? false : idn_to_ascii($host, IDNA_NONTRANSITIONAL_TO_ASCII | IDNA_CHECK_BIDI | IDNA_CHECK_CONTEXTJ | IDNA_USE_STD3_RULES, INTL_IDNA_VARIANT_UTS46);

        if (strlen($local) > 64 || preg_match(self::LOCAL, $local) !== 1 || $domain === false || preg_match(self::DOMAIN, $domain) !== 1) {
            return null;
        }

        $address = "$local@$domain";

        try {
            new Address($address);
        } catch (RfcComplianceException) {
            return null;
        }

        return strlen($address) <= 254 ? $address : null;
    }

    /**
     * Names the mailbox an address is delivered to, so its variants share one limit: what follows a plus sign does not count,
     * and neither do dots at Gmail.
     *
     * @param  string  $email  A normalised address
     * @return string What the limit is kept under, which is not an address to mail to
     */
    public static function mailbox(string $email): string
    {
        [$local, $domain] = explode('@', $email, 2) + [1 => ''];
        $plus = strpos($local, '+');
        $name = $plus === false || $plus === 0 ? $local : substr($local, 0, $plus);

        return in_array($domain, ['gmail.com', 'googlemail.com'], true) ? str_replace('.', '', $name).'@gmail.com' : "$name@$domain";
    }
}
