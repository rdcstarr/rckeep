<?php

namespace Tests\Feature;

use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * Clients below the minimum version are told to update.
 */
class ClientVersionTest extends TestCase
{
    use TalksToTheApi;

    public function test_a_client_below_the_minimum_is_told_to_update(): void
    {
        $this->clientVersion = '0.2.9';

        $this->api('POST', 'auth/params', ['email' => 'a@example.test'])->assertStatus(426)->assertExactJson(['error' => 'upgrade_required']);
    }

    public function test_a_client_at_or_above_the_minimum_is_served(): void
    {
        foreach (['0.3.0', '0.3.1', '1.0.0', '0.10.0'] as $version) {
            $this->clientVersion = $version;

            $this->api('POST', 'auth/params', ['email' => 'a@example.test'])->assertOk();
        }
    }

    public function test_a_prerelease_of_the_minimum_counts_as_the_minimum(): void
    {
        $this->postJson('/v1/auth/params', ['email' => 'a@example.test'], ['User-Agent' => 'Rckeep/0.3.0-rc.1 (macOS)'])->assertOk();
    }

    public function test_a_request_that_names_no_rckeep_version_is_told_to_update(): void
    {
        $this->postJson('/v1/auth/params', ['email' => 'a@example.test'], ['User-Agent' => 'curl/8'])->assertStatus(426);
        $this->postJson('/v1/auth/params', ['email' => 'a@example.test'], ['User-Agent' => 'NotRckeep/9.9.9'])->assertStatus(426);
    }

    public function test_the_refusal_comes_before_authentication(): void
    {
        $this->clientVersion = '0.1.0';

        $this->api('GET', 'vault')->assertStatus(426);
    }

    public function test_the_minimum_comes_from_configuration(): void
    {
        config(['rckeep.min_client_version' => '2.0.0']);

        $this->api('POST', 'auth/params', ['email' => 'a@example.test'])->assertStatus(426);
    }

    public function test_the_minimum_a_server_without_configuration_asks_for_is_the_release_of_the_account_service(): void
    {
        foreach ([null, ''] as $setting) {
            config(['rckeep.min_client_version' => $this->compiledMinimum($setting)]);

            $this->clientVersion = '0.3.5';
            $this->api('POST', 'auth/params', ['email' => 'a@example.test'])->assertStatus(426);

            $this->clientVersion = '0.3.6';
            $this->api('POST', 'auth/params', ['email' => 'a@example.test'])->assertOk();
        }
    }

    /**
     * Reads the minimum the config file settles on when the environment sets it to a given value, which the test suite's own setting hides.
     *
     * @param  string|null  $setting  What RCKEEP_MIN_CLIENT_VERSION holds, or null when it is not set at all
     * @return string The minimum client version the config file yields
     */
    private function compiledMinimum(?string $setting): string
    {
        $key = 'RCKEEP_MIN_CLIENT_VERSION';
        $before = ['env' => $_ENV[$key] ?? null, 'server' => $_SERVER[$key] ?? null, 'putenv' => getenv($key)];

        unset($_ENV[$key], $_SERVER[$key]);
        $setting === null ? putenv($key) : putenv("$key=$setting");

        try {
            return (require config_path('rckeep.php'))['min_client_version'];
        } finally {
            $before['env'] === null ? null : $_ENV[$key] = $before['env'];
            $before['server'] === null ? null : $_SERVER[$key] = $before['server'];
            $before['putenv'] === false ? putenv($key) : putenv("$key={$before['putenv']}");
        }
    }
}
