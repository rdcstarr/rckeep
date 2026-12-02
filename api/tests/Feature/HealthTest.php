<?php

namespace Tests\Feature;

use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * Health: the protocol and the deployed commit, for every client.
 */
class HealthTest extends TestCase
{
    use TalksToTheApi;

    /**
     * Removes the commit file a test wrote.
     */
    protected function tearDown(): void
    {
        @unlink(config('rckeep.commit_file'));

        parent::tearDown();
    }

    public function test_health_gives_the_protocol_as_an_integer_and_no_commit_when_none_was_written(): void
    {
        @unlink(config('rckeep.commit_file'));

        $response = $this->api('GET', 'health')->assertOk();

        $this->assertSame(['protocol' => 2, 'server' => 'https://rckeep.test', 'commit' => null], $response->json());
        $this->assertIsInt($response->json('protocol'));
    }

    public function test_health_gives_the_commit_written_at_deploy(): void
    {
        file_put_contents(config('rckeep.commit_file'), "f044001a2b3c\n");

        $this->api('GET', 'health')->assertOk()->assertJson(['commit' => 'f044001a2b3c']);
    }

    public function test_a_commit_file_that_is_not_a_commit_is_not_shown(): void
    {
        file_put_contents(config('rckeep.commit_file'), "not a commit; secret stuff\n");

        $this->api('GET', 'health')->assertOk()->assertJson(['commit' => null]);
    }

    public function test_health_answers_a_client_of_any_version_or_none(): void
    {
        $this->getJson('/v1/health', ['User-Agent' => 'Rckeep/0.0.1'])->assertOk()->assertJson(['protocol' => 2]);
        $this->getJson('/v1/health', ['User-Agent' => 'curl/8'])->assertOk()->assertJson(['protocol' => 2]);
    }

    public function test_a_commit_with_anything_before_or_after_it_is_not_shown(): void
    {
        foreach (['xx f044001a2b3c', 'f044001a2b3c yy', "yy\nf044001a2b3c", "f044001a2b3c\nyy"] as $written) {
            file_put_contents(config('rckeep.commit_file'), $written);

            $this->api('GET', 'health')->assertOk()->assertJson(['commit' => null]);
        }
    }

    public function test_a_commit_of_7_to_64_hexadecimal_digits_is_shown_and_no_other(): void
    {
        foreach (['f044001' => 'f044001', str_repeat('a', 64) => str_repeat('a', 64), 'f04400' => null, str_repeat('a', 65) => null, 'F044001A' => null] as $written => $shown) {
            file_put_contents(config('rckeep.commit_file'), $written);

            $this->assertSame($shown, $this->api('GET', 'health')->assertOk()->json('commit'));
        }
    }
}
