<?php

namespace Tests\Unit;

use App\Services\GitHubIdentity;
use App\Services\GoogleIdentity;
use App\Support\Origin;
use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;

/**
 * The server's own address, and the nonce and the verifier that name it.
 */
class OriginTest extends TestCase
{
    /**
     * Lists addresses an operator may write, with the origin the app has for each.
     *
     * @return array<string, array{0: string, 1: string}> The address and its origin
     */
    public static function origins(): array
    {
        return [
            'plain' => ['https://keep.example.test', 'https://keep.example.test'],
            'slash' => ['https://keep.example.test/', 'https://keep.example.test'],
            'case' => ['HTTPS://Keep.Example.TEST', 'https://keep.example.test'],
            'port' => ['https://keep.example.test:8443', 'https://keep.example.test:8443'],
            'default port' => ['https://keep.example.test:443', 'https://keep.example.test'],
            'one label' => ['https://localhost:8443/', 'https://localhost:8443'],
            'address' => ['https://192.0.2.7', 'https://192.0.2.7'],
        ];
    }

    #[DataProvider('origins')]
    public function test_an_address_is_spelled_as_the_app_spells_it(string $url, string $origin): void
    {
        $this->assertSame($origin, Origin::of($url));
    }

    /**
     * Lists what is not the https origin of a server.
     *
     * @return array<string, array{0: string}> The address
     */
    public static function refused(): array
    {
        return [
            'empty' => [''], 'no scheme' => ['keep.example.test'], 'http' => ['http://keep.example.test'],
            'path' => ['https://keep.example.test/rckeep'], 'query' => ['https://keep.example.test?x'], 'fragment' => ['https://keep.example.test#x'],
            'user' => ['https://me@keep.example.test'], 'space' => [' https://keep.example.test'], 'line' => ["https://keep.example.test\n"],
            'unicode' => ["https://k\u{00E9}ep.example.test"], 'empty label' => ['https://keep..test'], 'no host' => ['https://'], 'no port' => ['https://keep.example.test:'],
        ];
    }

    #[DataProvider('refused')]
    public function test_anything_else_is_refused(string $url): void
    {
        $this->assertNull(Origin::of($url));
    }

    public function test_the_nonce_is_the_one_the_app_asks_google_with(): void
    {
        $vectors = json_decode((string) file_get_contents(__DIR__.'/../vectors/google-nonces.json'), true, flags: JSON_THROW_ON_ERROR);

        foreach ($vectors as ['server' => $server, 'seed' => $seed, 'nonce' => $nonce]) {
            $this->assertSame($nonce, GoogleIdentity::nonce($server, $seed));
        }
    }

    public function test_the_verifier_is_the_one_the_app_asks_github_with(): void
    {
        $vectors = json_decode((string) file_get_contents(__DIR__.'/../vectors/github-verifiers.json'), true, flags: JSON_THROW_ON_ERROR);

        foreach ($vectors as ['server' => $server, 'seed' => $seed, 'verifier' => $verifier]) {
            $this->assertSame($verifier, GitHubIdentity::verifier($server, $seed));
            $this->assertSame(43, strlen($verifier));
        }
    }

    public function test_the_verifier_and_the_nonce_of_the_same_origin_and_seed_are_different_values(): void
    {
        $this->assertNotSame(GoogleIdentity::nonce('https://keep.example.test', 'seed'), GitHubIdentity::verifier('https://keep.example.test', 'seed'));
    }
}
