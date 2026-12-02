<?php

namespace Tests\ContractHttp;

use App\Support\Origin;
use RuntimeException;

/**
 * A client that only speaks HTTP to a base address, and reads the example files the way the Rust client's tests do.
 */
final class Wire
{
    /**
     * Binds the client to a server.
     *
     * @param  string  $base  The server's address, without a trailing slash or `/v1`
     */
    public function __construct(private readonly string $base) {}

    /**
     * Sends one request.
     *
     * @param  string  $method  The HTTP method
     * @param  string  $path  The path after `/v1/`
     * @param  array<string, mixed>|null  $body  The JSON body, if any
     * @param  array<string, string>  $headers  Request headers
     * @param  string|null  $raw  A body to send as it is, with whatever content type the headers name
     * @return array{status: int, headers: array<string, string>, json: mixed} What came back
     */
    public function send(string $method, string $path, ?array $body = null, array $headers = [], ?string $raw = null): array
    {
        $headers += ['User-Agent' => 'Rckeep/9.9.9', 'Accept' => 'application/json'];

        if ($body !== null) {
            $headers['Content-Type'] = 'application/json';
        }

        $context = stream_context_create(['http' => [
            'method' => $method,
            'header' => implode("\r\n", array_map(fn ($k, $v) => "$k: $v", array_keys($headers), $headers)),
            'content' => $raw ?? ($body === null ? '' : json_encode($body)),
            'ignore_errors' => true,
            'timeout' => 20,
        ]]);

        $text = @file_get_contents($this->base.'/v1/'.$path, false, $context);
        $received = http_get_last_response_headers();

        if ($text === false || $received === null) {
            throw new RuntimeException("No answer from {$this->base}/v1/$path");
        }

        preg_match('~HTTP/\S+ (\d{3})~', $received[0], $status);
        $answered = [];

        foreach (array_slice($received, 1) as $line) {
            [$name, $value] = array_pad(explode(':', $line, 2), 2, '');
            $answered[strtolower(trim($name))] = trim($value);
        }

        return ['status' => (int) $status[1], 'headers' => $answered, 'json' => json_decode($text, true)];
    }

    /**
     * Fills a template from an example file with concrete values of the kinds its placeholders name.
     *
     * @param  mixed  $template  A request body or header list with placeholders
     * @return mixed The same with random values
     */
    public static function materialize(mixed $template): mixed
    {
        if (is_array($template)) {
            return array_map(fn ($member) => self::materialize($member), $template);
        }

        if (! is_string($template)) {
            return $template;
        }

        return match (true) {
            $template === 'Bearer <token>' => 'Bearer 1|'.bin2hex(random_bytes(20)),
            $template === '<uuid>' => self::uuid(),
            $template === '<code:8 digits>' => '00000000',
            preg_match('/^<b64u:(\d+)>$/', $template, $m) === 1 => self::b64(random_bytes((int) $m[1])),
            default => $template,
        };
    }

    /**
     * Tells whether an answer has the shape an example file promises.
     *
     * @param  mixed  $expected  The example's value, placeholders included
     * @param  mixed  $actual  What the server said
     * @return bool True when it matches
     */
    public static function matches(mixed $expected, mixed $actual): bool
    {
        if (is_array($expected)) {
            if (! is_array($actual) || array_keys($expected) !== array_keys($actual)) {
                return false;
            }

            foreach ($expected as $key => $member) {
                if (! self::matches($member, $actual[$key])) {
                    return false;
                }
            }

            return true;
        }

        if (is_string($expected) && preg_match('/^<b64u:(\d+)>$/', $expected, $m) === 1) {
            return is_string($actual) && strlen((string) self::unb64($actual)) === (int) $m[1];
        }

        return match ($expected) {
            '<uuid>' => is_string($actual) && preg_match('/^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/', $actual) === 1,
            '<token>' => is_string($actual) && preg_match('/^\d+\|[A-Za-z0-9]{20,}$/', $actual) === 1,
            '<time>' => is_string($actual) && strtotime($actual) !== false,
            '<int>' => is_string($actual) && ctype_digit($actual),
            '<server>' => is_string($actual) && Origin::of($actual) === $actual,
            default => $expected === $actual,
        };
    }

    /**
     * Writes bytes as unpadded base64url.
     *
     * @param  string  $raw  The bytes
     * @return string The text
     */
    public static function b64(string $raw): string
    {
        return rtrim(strtr(base64_encode($raw), '+/', '-_'), '=');
    }

    /**
     * Reads unpadded base64url.
     *
     * @param  string  $text  The text
     * @return string|null The bytes, or null when it is not base64url
     */
    public static function unb64(string $text): ?string
    {
        $raw = base64_decode(strtr($text, '-_', '+/'), true);

        return $raw === false ? null : $raw;
    }

    /**
     * Makes a random version 4 UUID.
     *
     * @return string The UUID
     */
    public static function uuid(): string
    {
        $bytes = random_bytes(16);
        $bytes[6] = chr(ord($bytes[6]) & 0x0F | 0x40);
        $bytes[8] = chr(ord($bytes[8]) & 0x3F | 0x80);

        return vsprintf('%s%s-%s-%s-%s-%s%s%s', str_split(bin2hex($bytes), 4));
    }
}
