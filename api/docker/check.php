<?php

// Checks the container's configuration and its neighbours, using the configuration the application will run with.
// Usage: php docker/check.php config|database|mailer
// Anything that fails is one line on stderr and exit status 1, whatever the log level or channel.

use Illuminate\Contracts\Console\Kernel;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Mail;

require __DIR__.'/../vendor/autoload.php';

/**
 * Tries a probe until it passes or the attempts run out.
 *
 * @param  callable(): ?string  $probe  Returns null when the service answers, otherwise why it did not
 * @param  int  $attempts  How many times to try, two seconds apart
 * @return string|null Null when the service answered, otherwise the last reason
 */
function wait(callable $probe, int $attempts): ?string
{
    for ($try = 1; $try <= $attempts; $try++) {
        $problem = $probe();

        if ($problem === null) {
            return null;
        }

        if ($try < $attempts) {
            sleep(2);
        }
    }

    return $problem;
}

try {
    $app = require __DIR__.'/../bootstrap/app.php';
    // Booting is what refuses a bad server key, a mailer that is not smtp and another token endpoint than Google's.
    $app->make(Kernel::class)->bootstrap();
} catch (Throwable $e) {
    fwrite(STDERR, $e->getMessage().PHP_EOL);
    exit(1);
}

$problem = match ($argv[1] ?? '') {
    'config' => null,
    'database' => wait(function (): ?string {
        try {
            DB::connection()->getPdo();

            return null;
        } catch (Throwable $e) {
            return strtok($e->getMessage(), "\n");
        }
    }, 30),
    'mailer' => wait(function (): ?string {
        try {
            // Greets the server and takes encryption up as sending would, without signing in.
            $transport = Mail::createSymfonyTransport(['transport' => 'smtp', 'username' => null, 'password' => null] + config('mail.mailers.smtp'));
            $transport->start();
            $transport->stop();

            return null;
        } catch (Throwable $e) {
            return config('mail.mailers.smtp.host').':'.config('mail.mailers.smtp.port').': '.strtok($e->getMessage(), "\n");
        }
    }, 5),
    default => 'unknown check',
};

if ($problem !== null) {
    fwrite(STDERR, $problem.PHP_EOL);
    exit(1);
}
