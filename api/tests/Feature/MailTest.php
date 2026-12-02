<?php

namespace Tests\Feature;

use App\Mail\CodeMail;
use App\Models\Code;
use Illuminate\Contracts\Http\Kernel;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\Mail;
use Illuminate\Support\Facades\Route;
use PHPUnit\Framework\Attributes\DataProvider;
use Symfony\Component\Mailer\Exception\TransportExceptionInterface;
use Symfony\Component\Mime\Email;
use Tests\TestCase;

/**
 * The mail that carries a code: its two parts, what it loads, who sends it, who gets the replies and how it is worded.
 */
class MailTest extends TestCase
{
    /**
     * Sends a mail through the real mailer over the array transport and returns what would have left.
     *
     * @param  CodeMail  $mail  The mail to send
     * @return Email The message as the transport received it
     */
    private function sent(CodeMail $mail): Email
    {
        // The real mailer over the array transport, not the fake the other tests use.
        Mail::clearResolvedInstances();
        app()->forgetInstance('mail.manager');
        config(['mail.default' => 'array']);

        Mail::to('owner@example.test')->send($mail);

        $message = app('mailer')->getSymfonyTransport()->messages()->last()->getOriginalMessage();
        $this->assertInstanceOf(Email::class, $message);

        return $message;
    }

    /**
     * Gives the words a reader of the HTML part sees, without markup and with its spaces made single.
     *
     * @param  Email  $email  The message
     * @return string The visible words
     */
    private function visible(Email $email): string
    {
        // The line only an inbox list shows repeats what the card says, and would stand in for it here.
        $html = (string) preg_replace(['~<(style|title|head)\b.*?</\1>~s', '~<div style="display:none[^>]*>.*?</div>~s'], ' ', (string) $email->getHtmlBody());

        return trim((string) preg_replace('~\s+~u', ' ', html_entity_decode(strip_tags(str_replace('<', ' <', $html)), ENT_QUOTES | ENT_HTML5)));
    }

    public function test_the_mail_comes_from_noreply_with_replies_to_hi(): void
    {
        $email = $this->sent(new CodeMail('login', '12345678', 10));

        $this->assertSame('Your Rckeep code for rckeep.test', $email->getSubject());
        $this->assertSame('noreply@rckeep.com', $email->getFrom()[0]->getAddress());
        $this->assertSame(['hi@rckeep.com'], array_map(fn ($to) => $to->getAddress(), $email->getReplyTo()));
    }

    #[DataProvider('purposes')]
    public function test_both_parts_say_the_same(string $purpose, string $for, string $unasked): void
    {
        $email = $this->sent(new CodeMail($purpose, '04821377', 7));

        foreach ([$this->visible($email), (string) preg_replace('~\s+~', ' ', (string) $email->getTextBody())] as $part) {
            $this->assertStringContainsString('04821377', $part);
            $this->assertStringContainsString($for, $part);
            $this->assertStringContainsString('It is for the server rckeep.test. Type it only where Rckeep names that server.', $part);
            $this->assertStringContainsString('It works for 7 minutes and only once.', $part);
            $this->assertStringContainsString($unasked, $part);
        }
    }

    /**
     * Lists what each purpose says the code is for, and what it says to someone who did not ask for it.
     *
     * @return array<string, array{string, string, string}> The purpose, what the code is for, and the sentence for the others
     */
    public static function purposes(): array
    {
        return [
            'register' => ['register', 'create your account', 'If you did not ask for it, ignore this message: without the code no account is made.'],
            'login' => ['login', 'sign in on a new Mac', "If this was not you, someone knows your password. Give nobody this code, and change the password in Rckeep's Settings."],
            'recover' => ['recover', 'reset your password', 'If this was not you, someone has your recovery words. Give nobody this code.'],
        ];
    }

    public function test_the_code_is_one_run_of_text_and_the_only_eight_digits_of_either_part(): void
    {
        $email = $this->sent(new CodeMail('login', '04821377', 10));

        $this->assertMatchesRegularExpression('~>\s*04821377\s*<~', (string) $email->getHtmlBody());
        foreach ([(string) $email->getHtmlBody(), (string) $email->getTextBody()] as $part) {
            preg_match_all('~(?<!\d)\d{8}(?!\d)~', $part, $runs);
            $this->assertSame(['04821377'], $runs[0]);
        }
    }

    public function test_the_server_is_named_with_its_port_as_the_app_names_it(): void
    {
        config(['app.url' => 'https://Keep.Example.test:8443/']);
        $email = $this->sent(new CodeMail('login', '12345678', 10));

        $this->assertSame('Your Rckeep code for keep.example.test:8443', $email->getSubject());
        $this->assertStringContainsString('the server keep.example.test:8443.', (string) $email->getTextBody());
    }

    public function test_the_text_part_is_first_and_nothing_is_attached(): void
    {
        $email = $this->sent(new CodeMail('login', '12345678', 10));

        $this->assertStringStartsWith('multipart/alternative', $email->getBody()->getPreparedHeaders()->get('Content-Type')->getBodyAsString());
        $this->assertSame(['plain', 'html'], array_map(fn ($part) => $part->getMediaSubtype(), $email->getBody()->getParts()));
        $this->assertSame([], $email->getAttachments());
    }

    public function test_the_html_loads_nothing_from_the_network_and_links_only_to_the_website(): void
    {
        $html = (string) $this->sent(new CodeMail('login', '12345678', 10))->getHtmlBody();

        $this->assertDoesNotMatchRegularExpression('~<(img|script|link|iframe|object|embed|video|audio|source|svg|form)\b~i', $html);
        $this->assertDoesNotMatchRegularExpression('~\b(src|srcset|background|action|poster)\s*=~i', $html);
        $this->assertDoesNotMatchRegularExpression('~url\(|@import|@font-face~i', $html);
        preg_match_all('~https?://[^\s"\'<]+~', $html, $addresses);
        $this->assertSame(['https://rckeep.com'], array_values(array_unique($addresses[0])));
    }

    public function test_the_html_says_it_is_made_for_light_and_dark(): void
    {
        $html = (string) $this->sent(new CodeMail('login', '12345678', 10))->getHtmlBody();

        $this->assertStringContainsString('<meta name="color-scheme" content="light dark">', $html);
        $this->assertStringContainsString('@media (prefers-color-scheme: dark)', $html);
    }

    public function test_the_addresses_come_from_configuration(): void
    {
        config(['mail.from.address' => 'send@selfhost.test', 'mail.reply_to.address' => 'help@selfhost.test']);

        $email = $this->sent(new CodeMail('login', '12345678', 10));

        $this->assertSame('send@selfhost.test', $email->getFrom()[0]->getAddress());
        $this->assertSame('help@selfhost.test', $email->getReplyTo()[0]->getAddress());
    }

    public function test_the_words_come_through_the_translator_in_both_parts(): void
    {
        app('translator')->addLines(['mail.code.use' => 'Zum :purpose.', 'mail.code.purpose.recover' => 'Zurücksetzen & "mehr"'], 'en');

        $email = $this->sent(new CodeMail('recover', '87654321', 10));

        $this->assertStringContainsString('Zum Zurücksetzen & "mehr".', (string) $email->getTextBody());
        $this->assertStringContainsString('Zum Zurücksetzen & "mehr".', $this->visible($email));
        $this->assertStringContainsString('Zurücksetzen &amp; &quot;mehr&quot;', (string) $email->getHtmlBody());
    }

    public function test_the_mail_leaves_after_the_response_is_built_so_every_answer_takes_as_long(): void
    {
        $order = [];
        Route::middleware('api')->get('/v1/probe', function () use (&$order) {
            defer(function () use (&$order) {
                $order[] = 'deferred';
            });
            $order[] = 'handler';

            return response()->json([]);
        });

        $this->getJson('/v1/probe', ['User-Agent' => 'Rckeep/0.3.0']);

        $this->assertSame(['handler', 'deferred'], $order);
    }

    public function test_a_code_is_not_mailed_until_the_response_has_been_handled(): void
    {
        $kernel = app(Kernel::class);
        $request = Request::create('/v1/auth/register/start', 'POST', content: json_encode(['email' => 'owner@example.test']), server: [
            'CONTENT_TYPE' => 'application/json', 'HTTP_ACCEPT' => 'application/json', 'HTTP_USER_AGENT' => 'Rckeep/0.3.0',
        ]);

        $response = $kernel->handle($request);

        $this->assertSame(200, $response->getStatusCode());
        Mail::assertNothingSent();
        $this->assertSame(0, Code::query()->count());

        $kernel->terminate($request, $response);

        $this->assertSame(1, Code::query()->count());
        Mail::assertSent(CodeMail::class, 1);
    }

    /**
     * Sends a mail through the real SMTP mailer to a relay that offers sign-in and no encryption, and returns what it was told.
     *
     * @return array{said: string, refusal: string|null} Every command the relay got, and why the mailer gave up, if it did
     */
    private function sendThroughPlainRelay(): array
    {
        $server = stream_socket_server('tcp://127.0.0.1:0');
        [$ours, $theirs] = stream_socket_pair(STREAM_PF_UNIX, STREAM_SOCK_STREAM, STREAM_IPPROTO_IP);
        $relay = pcntl_fork();

        if ($relay === 0) {
            $client = stream_socket_accept($server, 10);
            $said = '';
            $message = false;
            fwrite($client, "220 relay\r\n");

            while (($line = fgets($client)) !== false) {
                $said .= $line;

                // A message's lines get no answer until the one that ends it.
                if ($message && rtrim($line) !== '.') {
                    continue;
                }

                $verb = strtoupper(substr($line, 0, 4));
                $message = $verb === 'DATA';
                @fwrite($client, match ($verb) {
                    'EHLO' => "250-relay\r\n250 AUTH PLAIN\r\n",
                    'AUTH' => "235 ok\r\n",
                    'DATA' => "354 go on\r\n",
                    'QUIT' => "221 bye\r\n",
                    default => "250 ok\r\n",
                });
            }

            fwrite($theirs, $said);
            posix_kill(posix_getpid(), SIGKILL);
        }

        fclose($theirs);
        config(['mail.default' => 'smtp']);
        config(['mail.mailers.smtp' => ['host' => '127.0.0.1', 'port' => (int) substr((string) strrchr((string) stream_socket_get_name($server, false), ':'), 1), 'username' => 'relay-user', 'password' => 'relay-password'] + config('mail.mailers.smtp')]);
        Mail::clearResolvedInstances();
        app()->forgetInstance('mail.manager');
        $refusal = null;

        try {
            Mail::to('owner@example.test')->send(new CodeMail('login', '04821377', 7));
        } catch (TransportExceptionInterface $e) {
            $refusal = $e->getMessage();
        }

        // Dropping the mailer hangs up, which is what ends the relay.
        Mail::clearResolvedInstances();
        app()->forgetInstance('mail.manager');
        app()->forgetInstance('mailer');
        gc_collect_cycles();
        fclose($server);
        $said = (string) stream_get_contents($ours);
        pcntl_waitpid($relay, $status);

        return ['said' => $said, 'refusal' => $refusal];
    }

    public function test_a_relay_that_offers_no_encryption_gets_no_password_and_no_message(): void
    {
        $sent = $this->sendThroughPlainRelay();

        $this->assertStringContainsString('TLS required', (string) $sent['refusal']);
        $this->assertStringContainsString('EHLO', $sent['said']);
        $this->assertStringNotContainsString('AUTH', $sent['said']);
        $this->assertStringNotContainsString('MAIL FROM', $sent['said']);
        $this->assertStringNotContainsString('04821377', $sent['said']);
    }

    public function test_the_operator_can_turn_encryption_off_for_a_relay_on_a_private_network(): void
    {
        config(['mail.mailers.smtp.require_tls' => false]);

        $sent = $this->sendThroughPlainRelay();

        $this->assertNull($sent['refusal']);
        $this->assertStringContainsString('AUTH PLAIN', $sent['said']);
        $this->assertStringContainsString('MAIL FROM', $sent['said']);
    }

    public function test_only_the_word_false_turns_encryption_off(): void
    {
        $required = function (?string $value): bool {
            $value === null ? putenv('MAIL_REQUIRE_TLS') : putenv("MAIL_REQUIRE_TLS=$value");
            $before = $_ENV['MAIL_REQUIRE_TLS'] ?? null;
            $beforeServer = $_SERVER['MAIL_REQUIRE_TLS'] ?? null;
            unset($_ENV['MAIL_REQUIRE_TLS'], $_SERVER['MAIL_REQUIRE_TLS']);

            if ($value !== null) {
                $_ENV['MAIL_REQUIRE_TLS'] = $_SERVER['MAIL_REQUIRE_TLS'] = $value;
            }

            try {
                return (require base_path('config/mail.php'))['mailers']['smtp']['require_tls'];
            } finally {
                putenv('MAIL_REQUIRE_TLS');
                unset($_ENV['MAIL_REQUIRE_TLS'], $_SERVER['MAIL_REQUIRE_TLS']);

                if ($before !== null) {
                    $_ENV['MAIL_REQUIRE_TLS'] = $before;
                }

                if ($beforeServer !== null) {
                    $_SERVER['MAIL_REQUIRE_TLS'] = $beforeServer;
                }
            }
        };

        foreach ([null, '', 'true', '0', 'no', 'off'] as $value) {
            $this->assertTrue($required($value), var_export($value, true));
        }

        $this->assertFalse($required('false'));
    }
}
