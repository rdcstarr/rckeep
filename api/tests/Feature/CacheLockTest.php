<?php

namespace Tests\Feature;

use App\Models\Account;
use App\Services\Throttle;
use App\Support\ServerKey;
use Illuminate\Support\Facades\DB;
use Tests\Concerns\TalksToTheApi;
use Tests\ConcurrentTestCase;
use Tests\Support\Race;

/**
 * Sweeping and forgetting counters never waits for a counter somebody else is counting.
 */
class CacheLockTest extends ConcurrentTestCase
{
    use TalksToTheApi;

    public function test_sweeping_expired_counters_skips_the_ones_another_request_holds_instead_of_waiting_for_them(): void
    {
        DB::table('cache')->insert([['key' => 'rckeep-cache-old-held', 'value' => '1', 'expiration' => time() - 100], ['key' => 'rckeep-cache-old-free', 'value' => '1', 'expiration' => time() - 100]]);

        $held = Race::holding(
            fn () => DB::table('cache')->where('key', 'rckeep-cache-old-held')->lockForUpdate()->get(),
            function () {
                app(Throttle::class)->prune();

                return DB::table('cache')->pluck('key')->all();
            },
            1.5,
        );

        $this->assertLessThan(0.8, $held['elapsed'], 'the sweep waited for a held row');
        $this->assertContains('rckeep-cache-old-held', $held['result']);
        $this->assertNotContains('rckeep-cache-old-free', $held['result']);
    }

    public function test_forgetting_an_accounts_counters_skips_a_counter_that_is_being_counted_instead_of_waiting_for_it(): void
    {
        $account = $this->createAccount('gone@example.test');
        $this->api('POST', 'auth/login', ['email' => 'gone@example.test', 'auth_key' => $this->bytes()]);
        $counted = DB::table('cache')->where('key', 'like', 'rckeep-cache-'.app(ServerKey::class)->mac('throttle:login:email', 'gone@example.test').'%')->orderBy('key')->first();

        $held = Race::holding(
            fn () => DB::table('cache')->where('key', $counted->key)->lockForUpdate()->get(),
            function () use ($account) {
                app(Throttle::class)->forget(Account::query()->findOrFail($account['account_id']));

                return true;
            },
            1.5,
        );

        $this->assertLessThan(0.8, $held['elapsed'], 'forgetting waited for a counter that was being counted');
    }
}
