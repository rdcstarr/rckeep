<?php

namespace Tests\Feature;

use App\Mail\CodeMail;
use App\Models\Account;
use App\Models\Code;
use App\Support\Secret;
use Illuminate\Contracts\Http\Kernel;
use Illuminate\Database\Events\TransactionCommitted;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Event;
use Illuminate\Support\Facades\Mail;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * Registration is handle-based like sign-in: the code belongs to the handle, and asking costs the same for every address.
 */
class RegistrationHandleTest extends TestCase
{
    use TalksToTheApi;

    /**
     * Sends the request that asks for a registration code and stops before the work deferred until after the response.
     *
     * @param  string  $email  The address
     * @return array{0: int, 1: list<string>} The status, and every statement the request itself ran
     */
    private function startUntilResponse(string $email): array
    {
        $kernel = app(Kernel::class);
        $request = Request::create('/v1/auth/register/start', 'POST', content: json_encode(['email' => $email]), server: [
            'CONTENT_TYPE' => 'application/json', 'HTTP_ACCEPT' => 'application/json', 'HTTP_USER_AGENT' => 'Rckeep/0.3.0',
        ]);
        DB::flushQueryLog();
        DB::enableQueryLog();

        $response = $kernel->handle($request);
        $statements = array_map(fn (array $query) => preg_replace('/\s+/', ' ', $query['query']), DB::getQueryLog());
        DB::disableQueryLog();

        return [$response->getStatusCode(), $statements];
    }

    public function test_asking_for_a_code_runs_the_same_statements_for_every_address_before_the_response_leaves(): void
    {
        // Made without asking for a code, so no counter of this address exists yet, as for the other two.
        $this->createGoogleAccount('taken@example.test');
        config(['rckeep.registration.open' => false, 'rckeep.registration.emails' => ['listed@example.test']]);
        Mail::fake();
        // The first request of an address starts its counters; after one, every address starts them the same way.
        $this->startUntilResponse('warmup@example.test');

        $runs = [];
        foreach (['listed@example.test', 'unlisted@example.test', 'taken@example.test'] as $email) {
            [$status, $statements] = $this->startUntilResponse($email);
            $this->assertSame(200, $status);
            $runs[$email] = $statements;
        }

        $this->assertSame($runs['listed@example.test'], $runs['unlisted@example.test']);
        $this->assertSame($runs['listed@example.test'], $runs['taken@example.test']);
        $this->assertSame(0, Code::query()->count());
        Mail::assertNothingSent();
    }

    public function test_eligibility_code_and_mail_all_happen_after_the_response_and_the_handle_is_the_one_answered(): void
    {
        $kernel = app(Kernel::class);
        $request = Request::create('/v1/auth/register/start', 'POST', content: json_encode(['email' => 'owner@example.test']), server: [
            'CONTENT_TYPE' => 'application/json', 'HTTP_ACCEPT' => 'application/json', 'HTTP_USER_AGENT' => 'Rckeep/0.3.0',
        ]);

        $response = $kernel->handle($request);
        $handle = json_decode((string) $response->getContent(), true)['handle'];

        $this->assertSame(0, Code::query()->count());
        Mail::assertNothingSent();

        $kernel->terminate($request, $response);

        $this->assertSame(Secret::hash('handle', $handle), Code::query()->sole()->handle_hash);
        Mail::assertSent(CodeMail::class, fn (CodeMail $m) => $m->hasTo('owner@example.test'));
    }

    public function test_an_address_that_may_not_register_gets_a_handle_and_nothing_else_even_after_the_deferred_work(): void
    {
        $this->createAccount('taken@example.test');
        Mail::fake();

        $before = Code::query()->count();
        $handle = $this->startRegistration('taken@example.test');

        $this->assertNotEmpty($handle);
        // A row stands behind the handle, with a code nobody was sent, so a guess finds one row whoever the address is.
        $this->assertSame($before + 1, Code::query()->count());
        $this->assertSame(1, Code::query()->where('handle_hash', $this->handleHash($handle))->count());
        Mail::assertNothingSent();
        $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => '12345678'])->assertStatus(403)->assertExactJson(['error' => 'invalid_code']);
    }

    public function test_nobody_can_burn_the_owners_code_without_knowing_the_owners_handle(): void
    {
        $handle = $this->startRegistration('owner@example.test');
        $code = $this->codeFor('owner@example.test');

        foreach (range(1, 12) as $i) {
            $this->api('POST', 'auth/register/verify', ['handle' => $this->bytes(), 'code' => sprintf('%08d', $i)])->assertStatus(403);
        }

        $this->assertSame(0, Code::query()->sole()->attempts);
        $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $code])->assertOk();
    }

    public function test_a_wrong_guess_costs_only_the_code_of_its_own_handle_a_try(): void
    {
        $first = $this->startRegistration('owner@example.test');
        $firstCode = $this->codeFor('owner@example.test');
        $second = $this->startRegistration('owner@example.test');
        $secondCode = $this->codeFor('owner@example.test');
        $wrong = $firstCode === '00000000' ? '11111111' : '00000000';

        foreach (range(1, 3) as $ignored) {
            $this->api('POST', 'auth/register/verify', ['handle' => $first, 'code' => $wrong])->assertStatus(403);
        }

        $this->assertSame([3, 0], [Code::query()->where('handle_hash', Secret::hash('handle', $first))->value('attempts'), Code::query()->where('handle_hash', Secret::hash('handle', $second))->value('attempts')]);
        $this->api('POST', 'auth/register/verify', ['handle' => $second, 'code' => $secondCode])->assertOk();
    }

    public function test_a_failed_verification_makes_one_write_to_the_codes_whether_or_not_the_handle_exists(): void
    {
        $handle = $this->startRegistration('owner@example.test');
        $code = $this->codeFor('owner@example.test');
        $wrong = $code === '00000000' ? '11111111' : '00000000';
        $writes = [];
        DB::listen(function ($query) use (&$writes) {
            if (preg_match('/^(update|insert)/i', $query->sql) && str_contains($query->sql, '"codes"')) {
                $writes[] = preg_replace('/\s+/', ' ', $query->sql);
            }
        });

        $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $wrong])->assertStatus(403);
        $real = $writes;
        $writes = [];
        $this->api('POST', 'auth/register/verify', ['handle' => $this->bytes(), 'code' => $wrong])->assertStatus(403);

        $this->assertCount(1, $real);
        $this->assertSame($real, $writes);
    }

    public function test_registration_checks_again_that_the_address_may_register(): void
    {
        $secrets = $this->secrets('owner@example.test');
        $grant = $this->grantFor('owner@example.test');
        config(['rckeep.registration.open' => false, 'rckeep.registration.emails' => []]);

        $this->api('POST', 'auth/register', $this->registrationBody($secrets, $grant))->assertStatus(403)->assertExactJson(['error' => 'registration_closed']);

        $this->assertSame(0, Account::query()->count());
    }

    public function test_the_handle_must_be_a_handle(): void
    {
        $this->api('POST', 'auth/register/verify', ['handle' => 'short', 'code' => '12345678'])->assertStatus(422);
        $this->api('POST', 'auth/register/verify', ['code' => '12345678'])->assertStatus(422);
        $this->api('POST', 'auth/register/verify', ['handle' => $this->bytes(), 'code' => '12345'])->assertStatus(422);
    }

    /**
     * Runs a request from start to finish and records every statement it ran and how many transactions it committed.
     *
     * @param  callable  $request  What to send
     * @return array{0: list<string>, 1: int} The statements, with their values left out, and the commits
     */
    private function trace(callable $request): array
    {
        $commits = 0;
        Event::listen(TransactionCommitted::class, function () use (&$commits) {
            $commits++;
        });
        DB::flushQueryLog();
        DB::enableQueryLog();

        $request();

        $statements = array_map(fn (array $q) => preg_replace('/\s+/', ' ', $q['query']), DB::getQueryLog());
        DB::disableQueryLog();

        return [$statements, $commits];
    }

    public function test_asking_for_a_code_runs_the_same_statements_and_commits_start_to_finish_for_every_address(): void
    {
        $this->createGoogleAccount('taken@example.test');
        config(['rckeep.registration.open' => false, 'rckeep.registration.emails' => ['listed@example.test']]);
        $this->startRegistration('warmup@example.test');

        $runs = [];
        foreach (['listed@example.test', 'unlisted@example.test', 'taken@example.test'] as $email) {
            $runs[$email] = $this->trace(fn () => $this->api('POST', 'auth/register/start', ['email' => $email])->assertOk());
        }

        $this->assertSame($runs['listed@example.test'], $runs['unlisted@example.test']);
        $this->assertSame($runs['listed@example.test'], $runs['taken@example.test']);
    }

    public function test_every_asked_for_handle_has_a_code_row_so_a_guess_reads_and_writes_exactly_one_whoever_it_was_for(): void
    {
        $this->createGoogleAccount('taken@example.test');
        config(['rckeep.registration.open' => false, 'rckeep.registration.emails' => ['listed@example.test']]);
        $handles = [];
        foreach (['listed@example.test', 'unlisted@example.test', 'taken@example.test'] as $email) {
            $handles[$email] = $this->startRegistration($email);
        }

        $this->assertSame(3, Code::query()->whereIn('handle_hash', array_map(fn (string $h) => $this->handleHash($h), $handles))->count());

        $runs = [];
        foreach ($handles as $email => $handle) {
            $runs[$email] = $this->trace(fn () => $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => '00000000'])->assertStatus(403));
        }

        $this->assertSame($runs['listed@example.test'], $runs['unlisted@example.test']);
        $this->assertSame($runs['listed@example.test'], $runs['taken@example.test']);
        foreach ($handles as $handle) {
            $this->assertLessThanOrEqual(1, Code::query()->where('handle_hash', $this->handleHash($handle))->value('attempts'));
        }
    }

    public function test_after_five_wrong_guesses_a_handle_is_no_longer_written_to_whoever_it_was_for(): void
    {
        $this->createGoogleAccount('taken@example.test');
        $handles = [$this->startRegistration('owner@example.test'), $this->startRegistration('taken@example.test')];

        foreach ($handles as $handle) {
            foreach (range(1, 5) as $ignored) {
                $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => '00000000'])->assertStatus(403);
            }
            // A row that is written gets a new version, and with it a new transaction id.
            $version = fn () => DB::scalar('select xmin::text from codes where handle_hash = ?', [$this->handleHash($handle)]);
            $before = $version();

            $this->api('POST', 'auth/register/verify', ['handle' => $handle, 'code' => '00000000'])->assertStatus(403);

            $this->assertSame($before, $version(), 'a handle that spent its tries was written to again');
            $this->assertSame(5, Code::query()->where('handle_hash', $this->handleHash($handle))->value('attempts'));
        }
    }

    public function test_the_pending_google_path_leaves_a_code_row_for_an_address_it_cannot_mail_and_is_deferred(): void
    {
        $this->createAccount('taken@own-domain.example');
        $this->standInGoogle(['email' => 'taken@own-domain.example']);
        Mail::fake();
        $kernel = app(Kernel::class);
        $request = Request::create('/v1/auth/google', 'POST', content: json_encode($this->googleBody()), server: [
            'CONTENT_TYPE' => 'application/json', 'HTTP_ACCEPT' => 'application/json', 'HTTP_USER_AGENT' => 'Rckeep/0.3.0',
        ]);
        $before = Code::query()->count();

        $response = $kernel->handle($request);
        $handle = json_decode((string) $response->getContent(), true)['handle'];

        $this->assertSame($before, Code::query()->count(), 'the pending work ran before the response had left');

        $kernel->terminate($request, $response);

        $this->assertSame(1, Code::query()->where('handle_hash', $this->handleHash($handle))->count());
        Mail::assertNothingSent();
    }

    /**
     * Hashes a handle the way the service stores it.
     *
     * @param  string  $handle  What a Mac holds
     * @return string The stored hash
     */
    private function handleHash(string $handle): string
    {
        return Secret::hash('handle', $handle);
    }
}
