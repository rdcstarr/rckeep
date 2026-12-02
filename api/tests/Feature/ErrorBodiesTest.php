<?php

namespace Tests\Feature;

use Illuminate\Database\Eloquent\ModelNotFoundException;
use Illuminate\Support\Facades\Route;
use PHPUnit\Framework\Attributes\DataProvider;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * Every failure a client can meet is one status and one stable code, whatever raised it.
 */
class ErrorBodiesTest extends TestCase
{
    use TalksToTheApi;

    /**
     * Lists the HTTP errors a route can raise and the code each is answered with.
     *
     * @return array<string, array{0: int, 1: string}> The status and the code
     */
    public static function httpErrors(): array
    {
        return [
            'not found' => [404, 'not_found'],
            'method not allowed' => [405, 'method_not_allowed'],
            'payload too large' => [413, 'payload_too_large'],
            'unsupported media type' => [415, 'unsupported_media_type'],
            'any other client error' => [418, 'http_error'],
            'any other server error' => [503, 'http_error'],
        ];
    }

    #[DataProvider('httpErrors')]
    public function test_an_http_error_is_answered_with_its_own_status_and_code(int $status, string $error): void
    {
        Route::get('/v1/probe/http-error', fn () => abort($status));

        $this->api('GET', 'probe/http-error')->assertStatus($status)->assertExactJson(['error' => $error]);
    }

    public function test_an_unknown_path_is_not_found_and_a_wrong_method_says_which_are_allowed(): void
    {
        $this->api('GET', 'no/such/path')->assertStatus(404)->assertExactJson(['error' => 'not_found']);

        $this->api('GET', 'auth/login')->assertStatus(405)->assertExactJson(['error' => 'method_not_allowed'])->assertHeader('Allow', 'POST');
    }

    public function test_a_model_that_is_not_found_is_answered_as_not_found(): void
    {
        Route::get('/v1/probe/model', fn () => throw new ModelNotFoundException);

        $this->api('GET', 'probe/model')->assertStatus(404)->assertExactJson(['error' => 'not_found']);
    }

    public function test_an_exception_nobody_expected_is_a_plain_server_error(): void
    {
        Route::get('/v1/probe/boom', fn () => throw new \RuntimeException('secret detail'));

        $this->api('GET', 'probe/boom')->assertStatus(500)->assertExactJson(['error' => 'server_error']);
    }
}
