<?php

namespace Tests\Feature;

use App\Providers\AppServiceProvider;
use Illuminate\Http\Middleware\TrustProxies;
use Illuminate\Support\Facades\Route;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * Whose forwarded address counts.
 */
class ProxyTest extends TestCase
{
    use TalksToTheApi;

    /**
     * Forgets which proxies a test trusted.
     */
    protected function tearDown(): void
    {
        TrustProxies::flushState();

        parent::tearDown();
    }

    /**
     * Asks a probe route which address the request came from when a forwarded one is sent.
     *
     * @return string The address the application saw
     */
    private function addressSeen(): string
    {
        Route::get('/v1/probe/address', fn () => response()->json(['ip' => request()->ip()]));

        return $this->api('GET', 'probe/address', headers: ['X-Forwarded-For' => '203.0.113.7'])->json('ip');
    }

    public function test_nobody_is_trusted_by_default_so_a_forwarded_address_is_ignored(): void
    {
        $this->assertSame('127.0.0.1', $this->addressSeen());
    }

    public function test_the_proxies_named_in_configuration_are_trusted_and_their_forwarded_address_counts(): void
    {
        config(['rckeep.trusted_proxies' => ['127.0.0.1']]);
        (new AppServiceProvider($this->app))->boot();

        $this->assertSame('203.0.113.7', $this->addressSeen());
    }

    public function test_a_trusted_proxy_is_believed_about_the_address_and_nothing_else(): void
    {
        config(['rckeep.trusted_proxies' => ['127.0.0.1']]);
        (new AppServiceProvider($this->app))->boot();
        Route::get('/v1/probe/forwarded', fn () => response()->json([request()->ip(), request()->getHost(), request()->getPort(), request()->getScheme(), request()->getBaseUrl()]));
        $plain = $this->api('GET', 'probe/forwarded')->json();

        $forwarded = $this->api('GET', 'probe/forwarded', headers: [
            'X-Forwarded-For' => '203.0.113.7', 'X-Forwarded-Host' => 'elsewhere.example', 'X-Forwarded-Port' => '444',
            'X-Forwarded-Proto' => 'https', 'X-Forwarded-Prefix' => '/prefix',
        ])->json();

        $this->assertSame(['203.0.113.7', ...array_slice($plain, 1)], $forwarded);
    }
}
