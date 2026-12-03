<?php

namespace App\Providers;

use App\Models\Session;
use App\Services\GitHubIdentity;
use App\Services\GoogleIdentity;
use App\Support\Origin;
use App\Support\ServerKey;
use Illuminate\Http\Middleware\TrustProxies;
use Illuminate\Http\Request;
use Illuminate\Support\ServiceProvider;
use Laravel\Sanctum\Sanctum;
use RuntimeException;

/**
 * Binds the server key and the sealed sessions, and guards the Google and GitHub endpoints.
 */
class AppServiceProvider extends ServiceProvider
{
    /**
     * Binds the one server key.
     */
    public function register(): void
    {
        $this->app->singleton(ServerKey::class, fn () => new ServerKey(config('rckeep.server_key')));
    }

    /**
     * Names the proxies whose forwarded address counts, and refuses to boot in production with a Google or GitHub endpoint that is not their own.
     */
    public function boot(): void
    {
        $this->refuseUnsafeProduction();
        Sanctum::usePersonalAccessTokenModel(Session::class);

        $proxies = (array) config('rckeep.trusted_proxies');

        if ($proxies !== []) {
            TrustProxies::at($proxies);
            TrustProxies::withHeaders(Request::HEADER_X_FORWARDED_FOR);
        }

        GoogleIdentity::guardTokenUrl($this->app->environment('production'), (string) config('services.google.token_url'));
        // A deploy puts this code in place before it caches the configuration again, and the one cached by a version without
        // GitHub has no entry for it: GitHub is then not offered, rather than every request refused until the cache is written.
        if (config()->has('services.github')) {
            GitHubIdentity::guardUrls($this->app->environment('production'), (string) config('services.github.token_url'), (string) config('services.github.api_url'));
        }
    }

    /**
     * Stops a production start whose mail would go nowhere, whose server key is bad or that does not know its own address, so it
     * fails at start and not at the first sign-in.
     */
    private function refuseUnsafeProduction(): void
    {
        // `composer install` and `key:generate` run before any configuration exists.
        if ($this->app->runningInConsole() && in_array($_SERVER['argv'][1] ?? '', ['package:discover', 'key:generate'], true)) {
            return;
        }

        $this->app->make(ServerKey::class);

        if ($this->app->environment('production') && config('mail.default') !== 'smtp') {
            throw new RuntimeException('The mailer must be smtp in production: a code that is logged, dropped or sent by a mailer nobody tested cannot be relied on to reach its owner.');
        }

        if ($this->app->environment('production') && Origin::current() === null) {
            throw new RuntimeException('APP_URL must be the https address clients use, by its host name, such as https://rckeep.example.com, with nothing after it: the accounts, sign-in with Google or GitHub and the mailed codes are made for it.');
        }
    }
}
