<?php

namespace Tests\Feature;

use App\Http\Requests\EmailRequest;
use App\Models\Account;
use App\Models\VaultItem;
use App\Providers\AppServiceProvider;
use App\Support\ServerKey;
use Illuminate\Http\UploadedFile;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Log;
use Illuminate\Support\Facades\Route;
use Illuminate\Support\Str;
use RuntimeException;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * What the service accepts on the wire: JSON only, clean text, one spelling of an address, and tokens it can look up.
 */
class InputTest extends TestCase
{
    use TalksToTheApi;

    public function test_a_form_encoded_body_is_refused_with_415_whatever_it_carries(): void
    {
        $account = $this->createAccount();

        $answer = $this->call('POST', '/v1/auth/login', [], [], [], [
            'HTTP_USER_AGENT' => 'Rckeep/0.3.0', 'HTTP_ACCEPT' => 'application/json', 'CONTENT_TYPE' => 'application/x-www-form-urlencoded',
        ], http_build_query(['email' => 'owner@example.test', 'auth_key' => $account['auth_key']]));

        $answer->assertStatus(415)->assertExactJson(['error' => 'unsupported_media_type']);
    }

    public function test_a_body_that_is_not_json_is_refused_and_so_is_a_secret_in_the_query_string(): void
    {
        $account = $this->createAccount();

        $this->call('POST', '/v1/auth/login', [], [], [], ['HTTP_USER_AGENT' => 'Rckeep/0.3.0', 'CONTENT_TYPE' => 'text/plain'], 'email=owner@example.test')->assertStatus(415);

        $query = http_build_query(['email' => 'owner@example.test', 'auth_key' => $account['auth_key']]);
        $this->api('POST', "auth/login?$query")->assertStatus(422)->assertExactJson(['error' => 'validation_failed']);
    }

    public function test_a_bodiless_post_is_still_fine(): void
    {
        $account = $this->createAccount();

        $this->api('POST', 'auth/logout', token: $account['token'])->assertOk();
    }

    public function test_a_name_with_control_characters_or_invisible_formatting_is_refused_in_every_place_it_is_taken(): void
    {
        $account = $this->createAccount();

        foreach (["Ma\nc", "Ma\0c", "Ma\u{202E}c", "Ma\u{200B}c", "Ma\u{7}c"] as $name) {
            $this->api('POST', 'auth/login/verify', ['challenge' => $this->bytes(), 'code' => '12345678', 'name' => $name])->assertStatus(422);
            $this->api('PUT', 'account/password', ['current_auth_key' => $account['auth_key'], 'kdf' => $account['kdf'], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73), 'name' => $name], $account['token'])->assertStatus(422);
            $this->api('POST', 'auth/google', $this->googleBody(['name' => $name]))->assertStatus(422);
            $this->api('POST', 'auth/register', ['name' => $name] + $this->registrationBody($this->secrets('x@example.test'), $this->bytes()))->assertStatus(422);
        }

        $this->api('POST', 'auth/login/verify', ['challenge' => $this->bytes(), 'code' => '12345678', 'name' => "Maria's MacBook Pro — acasă"])->assertStatus(403);
    }

    public function test_every_text_field_of_the_google_request_refuses_control_characters(): void
    {
        foreach (['code', 'verifier', 'redirect', 'nonce'] as $field) {
            $this->api('POST', 'auth/google', $this->googleBody([$field => ($field === 'verifier' ? str_repeat('v', 43) : 'text')."\x01"]))->assertStatus(422);
        }
    }

    public function test_a_body_that_is_not_valid_utf_8_is_refused_not_a_server_error(): void
    {
        $answer = $this->call('POST', '/v1/auth/login/verify', [], [], [], [
            'HTTP_USER_AGENT' => 'Rckeep/0.3.0', 'HTTP_ACCEPT' => 'application/json', 'CONTENT_TYPE' => 'application/json',
        ], "{\"challenge\":\"x\",\"code\":\"12345678\",\"name\":\"\xC3\x28\"}");

        $answer->assertStatus(422)->assertExactJson(['error' => 'validation_failed']);
    }

    public function test_an_address_has_one_spelling_whatever_case_unicode_form_or_domain_encoding_it_arrives_in(): void
    {
        $secrets = $this->secrets("jos\u{00E9}@m\u{00FC}nchen.example");
        $this->api('POST', 'auth/register', $this->registrationBody($secrets, $this->grantFor("Jos\u{00E9}@M\u{00FC}nchen.EXAMPLE")))->assertCreated();

        $this->assertSame('josé@xn--mnchen-3ya.example', Account::query()->sole()->email);

        foreach (["jose\u{0301}@munchen.example" => false, "JOS\u{00C9}@xn--mnchen-3ya.example" => true, "jos\u{00E9}@mu\u{0308}nchen.example" => true] as $spelling => $same) {
            $this->api('POST', 'auth/params', ['email' => $spelling])->assertOk();
            $login = $this->api('POST', 'auth/login', ['email' => $spelling, 'auth_key' => $secrets['auth_key']]);

            $this->assertSame($same, $login->getStatusCode() === 200, "$spelling");
        }
    }

    public function test_an_address_the_mailer_would_refuse_is_refused_before_anything_is_looked_up(): void
    {
        foreach (['no-at-sign', 'a@b@c.example', 'with space@example.test', "tab\t@example.test", '@example.test', 'a@', 'a@-bad-.example', 'a@exa mple.test', str_repeat('a', 250).'@example.test', "a\u{0000}@example.test", 'a@example..test', '.a@example.test', 'a..b@example.test'] as $address) {
            $this->api('POST', 'auth/params', ['email' => $address])->assertStatus(422);
            $this->api('POST', 'auth/register/start', ['email' => $address])->assertStatus(422);
        }
    }

    public function test_a_google_address_is_normalised_the_same_way_and_a_bad_one_is_a_bad_token(): void
    {
        $this->standInGoogle(['email' => 'New.Owner@GMAIL.com']);
        $this->api('POST', 'auth/google', $this->googleBody())->assertOk()->assertJsonPath('email', 'new.owner@gmail.com');

        $this->standInGoogle(['email' => 'not an address@gmail.com']);
        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(403)->assertExactJson(['error' => 'google_token_invalid']);
    }

    public function test_a_bearer_token_whose_id_does_not_fit_a_bigint_is_unauthenticated_not_a_server_error(): void
    {
        foreach (['99999999999999999999|'.Str::random(40), '9223372036854775808|'.Str::random(40), '-1|x', 'abc', '1|'.str_repeat('é', 10), str_repeat('9', 400).'|a'] as $token) {
            $this->api('GET', 'vault', token: $token)->assertStatus(401)->assertExactJson(['error' => 'unauthenticated']);
            $this->api('PUT', 'account/password', ['current_auth_key' => $this->bytes(), 'kdf' => ['m' => 262144, 't' => 3, 'p' => 4], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)], $token)->assertStatus(401);
        }
    }

    public function test_a_guest_gets_401_whatever_it_accepts(): void
    {
        foreach (['text/html', 'application/json', '*/*', ''] as $accept) {
            foreach ([['GET', 'vault'], ['POST', 'auth/logout'], ['GET', 'auth/approvals'], ['PUT', 'account/google'], ['DELETE', 'account/google']] as [$method, $path]) {
                $this->api($method, $path, headers: ['Accept' => $accept])->assertStatus(401)->assertExactJson(['error' => 'unauthenticated']);
            }
        }
    }

    public function test_database_errors_are_reported_as_sqlstate_and_sql_only_and_never_with_the_values(): void
    {
        $log = sys_get_temp_dir().'/rckeep-sql-'.bin2hex(random_bytes(5)).'.log';
        config(['logging.default' => 'single', 'logging.channels.single.path' => $log, 'logging.channels.single.level' => 'debug', 'app.debug' => true]);
        Log::forgetChannel('single');
        $this->createAccount('owner@example.test');
        Route::post('/v1/probe/duplicate', function () {
            DB::table('accounts')->insert(['id' => (string) Str::uuid(), 'email' => 'owner@example.test', 'kdf_m' => 1, 'kdf_t' => 1, 'kdf_p' => 1, 'password_verifier' => 'v-secret-value', 'password_slot' => 'x', 'recovery_verifier' => 'y', 'recovery_slot' => 'z']);
        });

        $this->api('POST', 'probe/duplicate')->assertStatus(500)->assertExactJson(['error' => 'server_error']);

        $text = (string) file_get_contents($log);
        unlink($log);
        $this->assertStringContainsString('SQLSTATE[23505]', $text);
        $this->assertStringContainsString('insert into "accounts"', $text);
        foreach (['owner@example.test', 'v-secret-value', 'DETAIL', 'Key (email)'] as $value) {
            $this->assertStringNotContainsString($value, $text);
        }
        $this->assertTrue(config('database.connections.pgsql.mask_bindings_in_exception_messages'));
    }

    public function test_a_revision_may_be_as_large_as_the_largest_a_mac_can_name_and_the_header_accepts_the_same(): void
    {
        $account = $this->createAccount();
        $id = (string) Str::uuid();
        $item = fn (int $revision) => ['kind' => 'storage', 'revision' => $revision, 'deleted' => false, 'ciphertext' => $this->bytes(553)];
        $near = 9007199254740990;
        $max = 9007199254740991;

        $this->api('PUT', "vault/items/$id", $item(1), $account['token'], ['If-None-Match' => '*'])->assertCreated();
        // No one write gets this far, and what is stored may still say it, as after years of writes.
        VaultItem::query()->whereKey($id)->update(['revision' => $near]);
        $this->api('PUT', "vault/items/$id", $item($max), $account['token'], ['If-Match' => (string) $near])->assertOk()->assertJsonPath('item.revision', $max);
        $this->api('PUT', "vault/items/$id", $item($max), $account['token'], ['If-Match' => (string) $max])->assertStatus(422);
        $this->api('PUT', "vault/items/$id", $item(5), $account['token'], ['If-Match' => '9007199254740992'])->assertStatus(422)->assertExactJson(['error' => 'precondition_required']);
        $this->api('PUT', "vault/items/$id", $item(5), $account['token'], ['If-Match' => '00000000000000000001'])->assertStatus(422);
    }

    public function test_a_successful_write_answers_with_the_row_the_update_returned_and_reads_nothing_after_it(): void
    {
        $account = $this->createAccount();
        $id = (string) Str::uuid();
        $item = ['kind' => 'storage', 'revision' => 1, 'deleted' => false, 'ciphertext' => $this->bytes(553)];
        $this->api('PUT', "vault/items/$id", $item, $account['token'], ['If-None-Match' => '*'])->assertCreated();

        $statements = [];
        DB::listen(function ($query) use (&$statements) {
            if (str_contains($query->sql, 'vault_items')) {
                $statements[] = $query->sql;
            }
        });
        $this->api('PUT', "vault/items/$id", ['revision' => 2] + $item, $account['token'], ['If-Match' => '1'])->assertOk();

        $this->assertCount(1, $statements);
        $this->assertStringStartsWith('update', $statements[0]);
        $this->assertStringContainsString('returning', $statements[0]);
    }

    public function test_in_production_only_the_smtp_mailer_lets_the_application_boot(): void
    {
        $this->app['env'] = 'production';
        config(['services.google.token_url' => 'https://oauth2.googleapis.com/token']);

        foreach (['log', 'array', 'failover', 'roundrobin', 'ses', 'postmark', 'resend', 'sendmail', 'mailgun', 'mailpit'] as $mailer) {
            config(['mail.default' => $mailer]);

            $this->assertStringContainsString('smtp', (string) $this->bootRefusal(), "the $mailer mailer was accepted in production");
        }

        config(['mail.default' => 'smtp']);
        $this->assertNull($this->bootRefusal());
    }

    public function test_in_production_only_an_https_address_of_its_own_lets_the_application_boot(): void
    {
        $this->app['env'] = 'production';
        config(['mail.default' => 'smtp', 'services.google.token_url' => 'https://oauth2.googleapis.com/token']);

        foreach (['', 'http://localhost', 'http://keep.example.test', 'keep.example.test', 'https://keep.example.test/rckeep'] as $url) {
            config(['app.url' => $url]);

            $this->assertStringContainsString('APP_URL', (string) $this->bootRefusal(), "$url was accepted in production");
        }

        config(['app.url' => 'https://keep.example.test']);
        $this->assertNull($this->bootRefusal());
    }

    public function test_a_bad_or_missing_server_key_fails_at_boot_not_at_the_first_sign_in(): void
    {
        foreach ([null, '', 'not base64!', base64_encode('short')] as $key) {
            config(['rckeep.server_key' => $key]);
            $this->app->forgetInstance(ServerKey::class);

            $this->assertStringContainsString('RCKEEP_SERVER_KEY', (string) $this->bootRefusal(), 'a bad server key booted');
        }
    }

    public function test_registration_is_open_only_for_a_value_that_means_true(): void
    {
        $set = function (string $value): void {
            $_ENV['REGISTRATION_OPEN'] = $_SERVER['REGISTRATION_OPEN'] = $value;
            putenv("REGISTRATION_OPEN=$value");
        };
        $open = function () {
            return (bool) (require config_path('rckeep.php'))['registration']['open'];
        };

        foreach (['true', '1', 'on', 'yes', 'TRUE'] as $value) {
            $set($value);
            $this->assertTrue($open(), $value);
        }

        foreach (['false', '0', 'off', 'no', '', 'banana', 'null', 'FALSE'] as $value) {
            $set($value);
            $this->assertFalse($open(), $value);
        }

        $set('true');
    }

    public function test_the_production_guard_stops_every_command_but_the_two_that_run_before_there_is_any_configuration(): void
    {
        $this->app['env'] = 'production';
        config(['mail.default' => 'smtp', 'rckeep.server_key' => 'not a key', 'services.google.token_url' => 'https://oauth2.googleapis.com/token']);
        $argv = $_SERVER['argv'] ?? [];

        try {
            foreach (['package:discover', 'key:generate'] as $command) {
                $_SERVER['argv'] = ['artisan', $command];
                $this->app->forgetInstance(ServerKey::class);

                $this->assertNull($this->bootRefusal(), "$command was stopped by the guard");
            }

            foreach (['migrate', 'account:delete', 'optimize', 'about'] as $command) {
                $_SERVER['argv'] = ['artisan', $command];
                $this->app->forgetInstance(ServerKey::class);

                $this->assertStringContainsString('RCKEEP_SERVER_KEY', (string) $this->bootRefusal(), "$command was exempt from the production guard");
            }
        } finally {
            $_SERVER['argv'] = $argv;
        }
    }

    public function test_the_stand_in_token_endpoint_is_refused_in_production_with_its_own_message_not_a_mailers(): void
    {
        $this->app['env'] = 'production';
        config(['mail.default' => 'smtp', 'services.google.token_url' => 'https://google.test/token']);

        $this->assertStringContainsString('GOOGLE_TOKEN_URL', (string) $this->bootRefusal());
    }

    /**
     * Boots the application's provider and says what stopped it.
     *
     * @return string|null The message of the refusal, or null when it booted
     */
    private function bootRefusal(): ?string
    {
        try {
            (new AppServiceProvider($this->app))->boot();
        } catch (RuntimeException $e) {
            return $e->getMessage();
        }

        return null;
    }

    public function test_a_request_reads_only_what_was_validated_whatever_the_query_string_adds(): void
    {
        Route::post('/v1/probe/all', fn (EmailRequest $request) => response()->json(['all' => $request->all(), 'only' => $request->all('email'), 'name' => $request->input('name', 'none')]));

        $answer = $this->api('POST', 'probe/all?name=Query&extra=1&email=query@example.test', ['email' => 'Body@Example.test', 'extra' => 'body'])->assertOk();

        $this->assertSame(['email' => 'Body@Example.test'], $answer->json('all'));
        $this->assertSame(['email' => 'Body@Example.test'], $answer->json('only'));
        $this->assertSame('none', $answer->json('name'));
    }

    public function test_a_query_string_never_reaches_the_application_on_sign_in_google_or_a_password_change(): void
    {
        $account = $this->createAccount();
        $token = fn () => DB::table('personal_access_tokens')->orderByDesc('id')->value('name');

        foreach (['?name=Query', '?name[]=x', '?name[a]=b'] as $query) {
            $challenge = $this->api('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])->json('challenge');
            $this->api('POST', "auth/login/verify$query", ['challenge' => $challenge, 'code' => $this->codeFor($account['email'])])->assertOk();
            $this->assertSame('Mac', $token(), "login verify $query");
        }

        $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $this->standInGoogle();
        foreach (['?name=Query', '?name[]=x'] as $query) {
            $this->api('POST', "auth/google$query", array_diff_key($this->googleBody(), ['name' => 1]))->assertOk();
            $this->assertSame('Mac', DB::table('google_challenges')->orderByDesc('created_at')->value('mac_name'), "google $query");
        }

        $body = fn () => ['current_auth_key' => $account['auth_key'], 'kdf' => $account['kdf'], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)];
        $session = $this->signIn($account);
        $this->api('PUT', 'account/password?grant=x', $body(), $session)->assertOk();
    }

    public function test_a_query_string_cannot_fill_a_field_the_body_left_out(): void
    {
        $account = $this->createAccount();
        $this->api('PUT', 'account/password?current_auth_key='.$account['auth_key'], ['kdf' => $account['kdf'], 'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73)], $account['token'])->assertStatus(422);
        $this->api('POST', 'auth/login/verify?code=12345678', ['challenge' => $this->bytes()])->assertStatus(422);
    }

    public function test_the_console_commands_read_an_address_the_way_the_api_does(): void
    {
        $secrets = $this->secrets("jos\u{00E9}@m\u{00FC}nchen.example");
        $this->api('POST', 'auth/register', $this->registrationBody($secrets, $this->grantFor("jos\u{00E9}@m\u{00FC}nchen.example")))->assertCreated();
        $spelling = "JOS\u{00C9}@M\u{00DC}NCHEN.EXAMPLE";

        $this->assertSame(0, $this->artisan('account:end-sessions', ['email' => $spelling]));
        $this->assertSame(0, DB::table('personal_access_tokens')->count());
        $this->assertSame(0, $this->artisan('account:delete', ['email' => $spelling, '--force' => true]));
        $this->assertSame(0, Account::query()->count());
    }

    public function test_a_header_that_is_not_a_bearer_token_is_not_looked_at_where_no_token_is_needed(): void
    {
        foreach (['Basic dXNlcjpwYXNz', 'Bearer', 'Bearer x', 'Bearer 99999999999999999999|abcdefghijklmnopqrstuvwxyz', 'Token abc'] as $header) {
            $this->api('GET', 'health', headers: ['Authorization' => $header])->assertOk();
            $this->api('POST', 'auth/params', ['email' => 'a@example.test'], headers: ['Authorization' => $header])->assertOk();
            $this->api('GET', 'auth/google', headers: ['Authorization' => $header])->assertOk();
        }
    }

    public function test_a_header_that_is_not_a_bearer_token_is_unauthenticated_where_a_session_is_needed(): void
    {
        foreach (['Basic dXNlcjpwYXNz', 'Bearer x', 'Bearer 99999999999999999999|abcdefghijklmnopqrstuvwxyz'] as $header) {
            $this->api('GET', 'vault', headers: ['Authorization' => $header])->assertStatus(401);
            $this->api('GET', 'auth/approvals', headers: ['Authorization' => $header])->assertStatus(401);
        }
    }

    public function test_sanctum_puts_no_prefix_before_a_token_so_the_shape_check_and_the_tokens_agree(): void
    {
        $this->assertSame('', config('sanctum.token_prefix'));
    }

    public function test_a_multipart_body_is_refused_with_415_like_every_other_form(): void
    {
        $account = $this->createAccount();
        $file = UploadedFile::fake()->createWithContent('secret.txt', 'x');

        foreach ([['email' => $account['email'], 'auth_key' => $account['auth_key']], []] as $fields) {
            $this->call('POST', '/v1/auth/login', $fields, [], ['upload' => $file], [
                'HTTP_USER_AGENT' => 'Rckeep/0.3.0', 'HTTP_ACCEPT' => 'application/json', 'CONTENT_TYPE' => 'multipart/form-data; boundary=xyz',
            ])->assertStatus(415)->assertExactJson(['error' => 'unsupported_media_type']);
        }

        $this->call('POST', '/v1/auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']], [], [], [
            'HTTP_USER_AGENT' => 'Rckeep/0.3.0', 'HTTP_ACCEPT' => 'application/json', 'CONTENT_TYPE' => 'multipart/form-data; boundary=xyz',
        ])->assertStatus(415);
    }
}
