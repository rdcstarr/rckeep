<?php

namespace Tests\Support;

use App\Support\B64;
use App\Support\Origin;
use Illuminate\Support\Str;
use LogicException;

/**
 * Collects request and response examples, with every value that changes from run to run replaced by a typed placeholder,
 * and writes them as one JSON file per endpoint for the client's tests to read.
 */
final class Contract
{
    private const LITERAL = ['error', 'status', 'state', 'reason', 'kind'];

    /**
     * @var array<string, array<int, array<string, mixed>>> The examples by endpoint, in the order they were recorded
     */
    private array $examples = [];

    /**
     * Notes one exchange.
     *
     * @param  string  $endpoint  The method and the path template, such as `PUT vault/items/{uuid}`
     * @param  string  $name  What the example shows: `success`, or the refusal's code
     * @param  array<string, string>  $requestHeaders  The headers the client sent that matter to the contract
     * @param  array<string, mixed>  $body  The request body
     * @param  int  $status  The response status
     * @param  array<string, string>  $responseHeaders  The response headers that matter to the contract
     * @param  mixed  $json  The response body
     */
    public function record(string $endpoint, string $name, array $requestHeaders, array $body, int $status, array $responseHeaders, mixed $json): void
    {
        $this->examples[$endpoint][] = [
            'name' => $name,
            'request' => array_filter(['headers' => $this->normalize($requestHeaders), 'body' => $body === [] ? null : $this->normalize($body)], fn ($v) => $v !== null),
            'response' => array_filter(['status' => $status, 'headers' => $responseHeaders === [] ? null : $this->normalize($responseHeaders), 'body' => $json === null ? null : $this->normalize($json)], fn ($v) => $v !== null),
        ];
    }

    /**
     * Writes what was recorded as the files that would hold it.
     *
     * @return array<string, string> The file contents by file name
     */
    public function files(): array
    {
        $files = [];

        foreach ($this->examples as $endpoint => $examples) {
            [$method, $path] = explode(' ', $endpoint, 2);
            $name = strtolower($method).'-'.trim((string) preg_replace('/[^a-z0-9]+/', '-', strtolower($path)), '-').'.json';
            $document = ['endpoint' => "$method /v1/$path", 'examples' => $examples];
            foreach ($examples as $example) {
                $error = $example['response']['body']['error'] ?? '';

                if (str_starts_with((string) $error, '<')) {
                    throw new LogicException("An error code of $endpoint was taken for a placeholder.");
                }
            }

            $files[$name] = json_encode($document, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE | JSON_THROW_ON_ERROR)."\n";
        }

        ksort($files);

        return $files;
    }

    /**
     * Replaces the values that differ between runs with placeholders that name their kind.
     *
     * @param  mixed  $value  A body, a header list or one of their members
     * @return mixed The same shape with placeholders
     */
    public function normalize(mixed $value): mixed
    {
        if (is_array($value)) {
            $normalised = [];

            foreach ($value as $key => $member) {
                // The eight digits of a mailed code are made anew every time.
                $isCode = $key === 'code' && is_string($member) && preg_match('/^\d{8}$/', $member) === 1;
                $normalised[$key] = match (true) {
                    $isCode => '<code:8 digits>',
                    // Words of the contract itself, which can look like base64url, are never placeholders.
                    in_array($key, self::LITERAL, true) => $member,
                    default => $this->normalize($member),
                };
            }

            return $normalised;
        }

        if (! is_string($value)) {
            return $value;
        }

        $value = (string) preg_replace('/^Bearer \d+\|[A-Za-z0-9]+$/', 'Bearer <token>', $value);

        return match (true) {
            $value === Origin::current() => '<server>',
            Str::isUuid($value) => '<uuid>',
            preg_match('/^\d+\|[A-Za-z0-9]{20,}$/', $value) === 1 => '<token>',
            preg_match('/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d[+-]\d\d:\d\d$/', $value) === 1 => '<time>',
            strlen($value) >= 20 && B64::decode($value) !== null => '<b64u:'.strlen((string) B64::decode($value)).'>',
            default => $value,
        };
    }
}
