<?php

namespace Tests\Support;

use Closure;
use Illuminate\Support\Facades\DB;
use RuntimeException;

/**
 * Runs closures at the same moment in separate processes, each with its own database connection.
 */
final class Race
{
    /**
     * Forks one process per job, holds them at a barrier until all are ready, releases them together and collects what each returned.
     *
     * @param  list<Closure>  $jobs  What each process does; the return value must be serializable
     * @return list<mixed> What each job returned, in order, or a message if it threw
     */
    public static function run(array $jobs): array
    {
        // Children must not inherit a live connection: closing it in one would close it for all.
        DB::disconnect();

        $children = [];

        foreach ($jobs as $job) {
            // One pair of sockets per child: a stream buffers what it reads, so a shared one hands every byte to its first reader.
            [$ready, $go, $results] = [self::pair(), self::pair(), self::pair()];
            $pid = pcntl_fork();

            if ($pid === -1) {
                throw new RuntimeException('Could not fork.');
            }

            if ($pid === 0) {
                self::child($job, $ready, $go, $results);
            }

            fclose($results[1]);
            $children[] = [$pid, $ready[0], $go[1], $results[0]];
        }

        foreach ($children as [, $ready]) {
            fread($ready, 1);
        }

        foreach ($children as [, , $go]) {
            fwrite($go, 'g');
        }

        $out = [];

        foreach ($children as $index => [$pid, , , $results]) {
            stream_set_timeout($results, 60);
            $out[$index] = unserialize((string) stream_get_contents($results));
            pcntl_waitpid($pid, $status);
        }

        return $out;
    }

    /**
     * Makes a connected pair of streams.
     *
     * @return array{0: resource, 1: resource} Both ends
     */
    private static function pair(): array
    {
        $pair = stream_socket_pair(STREAM_PF_UNIX, STREAM_SOCK_STREAM, STREAM_IPPROTO_IP);

        return [$pair[0], $pair[1]];
    }

    /**
     * Runs inside a forked process: connects, waits at the barrier, does the job, reports and dies without running any shutdown.
     *
     * @param  Closure  $job  The work
     * @param  array{0: resource, 1: resource}  $ready  Where the process says it is ready
     * @param  array{0: resource, 1: resource}  $go  Where the process waits to be released
     * @param  array{0: resource, 1: resource}  $results  Where the process reports
     */
    private static function child(Closure $job, array $ready, array $go, array $results): never
    {
        try {
            DB::connection()->getPdo();
            fwrite($ready[1], 'r');
            fread($go[0], 1);
            $result = $job();
        } catch (\Throwable $e) {
            $result = 'threw: '.$e::class.': '.$e->getMessage();
        }

        fwrite($results[1], serialize($result));
        fclose($results[1]);

        // A normal exit would run PHPUnit's shutdown in a process that is only a copy of it.
        posix_kill(posix_getpid(), SIGKILL);
        exit(0);
    }

    /**
     * Holds the row lock of an account in another process while a job runs here, and says how long the job waited and,
     * halfway through, whether another row the job might have touched was still free to lock.
     *
     * @param  string  $accountId  The account whose row is locked
     * @param  Closure  $job  What to run while the lock is held
     * @param  float  $seconds  How long the lock is held
     * @param  Closure|null  $probe  Tries to lock a row with NOWAIT and throws when it cannot, which shows the job reached it before the account's lock
     * @param  Closure|null  $during  A change the holder makes under the lock, committed with it, which a job that rechecks after waiting will see
     * @return array{elapsed: float, result: mixed, free: bool|null} How long the job took, what it returned, and whether the probed row was free (null when there was no probe)
     */
    public static function whileLocked(string $accountId, Closure $job, float $seconds = 1.0, ?Closure $probe = null, ?Closure $during = null): array
    {
        DB::disconnect();

        $ready = self::pair();
        $report = self::pair();
        $pid = pcntl_fork();

        if ($pid === 0) {
            DB::transaction(function () use ($accountId, $ready, $report, $seconds, $probe, $during): void {
                DB::table('accounts')->where('id', $accountId)->lockForUpdate()->first();
                fwrite($ready[1], 'r');
                usleep((int) ($seconds * 500_000));

                if ($during !== null) {
                    $during();
                }

                if ($probe !== null) {
                    try {
                        DB::transaction($probe);
                        fwrite($report[1], 'f');
                    } catch (\Throwable) {
                        fwrite($report[1], 'l');
                    }
                }

                usleep((int) ($seconds * 500_000));
            });

            posix_kill(posix_getpid(), SIGKILL);
            exit(0);
        }

        fread($ready[0], 1);
        $start = microtime(true);
        $result = $job();
        $elapsed = microtime(true) - $start;
        pcntl_waitpid($pid, $status);

        return ['elapsed' => $elapsed, 'result' => $result, 'free' => $probe === null ? null : fread($report[0], 1) === 'f'];
    }

    /**
     * Runs a change in another process, inside a transaction that stays open while a job runs here, and says how long the job waited.
     *
     * @param  Closure  $holder  What the other process does and keeps uncommitted, such as a row being inserted
     * @param  Closure  $job  What to run here meanwhile
     * @param  float  $seconds  How long the transaction stays open after the holder has run
     * @return array{elapsed: float, result: mixed} How long the job took, and what it returned
     */
    public static function holding(Closure $holder, Closure $job, float $seconds = 1.0): array
    {
        DB::disconnect();

        $ready = self::pair();
        $pid = pcntl_fork();

        if ($pid === 0) {
            DB::transaction(function () use ($holder, $ready, $seconds): void {
                $holder();
                fwrite($ready[1], 'r');
                usleep((int) ($seconds * 1_000_000));
            });

            posix_kill(posix_getpid(), SIGKILL);
            exit(0);
        }

        fread($ready[0], 1);
        $start = microtime(true);
        $result = $job();
        $elapsed = microtime(true) - $start;
        pcntl_waitpid($pid, $status);

        return ['elapsed' => $elapsed, 'result' => $result];
    }
}
