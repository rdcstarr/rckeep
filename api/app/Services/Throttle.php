<?php

namespace App\Services;

use App\Exceptions\ApiException;
use App\Models\Account;
use App\Support\Email;
use App\Support\ServerKey;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\DB;

/**
 * Slows guessing down rather than locking anybody out: every attempt is counted first, atomically, and the one that
 * passes the maximum is refused with the time to wait. Keys are keyed hashes, so the cache names no address and no email.
 */
class Throttle
{
    // Counters deleted by one sweep; the next request sweeps the next batch.
    private const BATCH = 200;

    private const HOUR = 3600;

    // The scopes whose keys are made from an email, so an account's rows can be found and deleted with it.
    private const EMAIL_SCOPES = ['params', 'register', 'login', 'recover', 'mail:register', 'mail:login', 'mail:recover'];

    // How many times a client's own limit each wider network it belongs to has: an IPv6 /64, /56 and /48.
    private const WIDER = 4;

    /**
     * Wires the limiter and the key hashes are made with.
     *
     * @param  ServerKey  $server  The pepper the keys are hashed with
     */
    public function __construct(private readonly ServerKey $server) {}

    /**
     * Counts a request against the networks it came from and, when there is an email, against that email from those
     * networks (strict) and against the email from anywhere, within one scope. Past the ceiling of an email each network
     * keeps a few attempts, so strangers slow its owner down and do not lock anybody out, until a ceiling nobody passes.
     *
     * @param  Request  $request  The request, for its address
     * @param  string  $scope  The family of endpoints that share the limits
     * @param  string|null  $email  The normalised email the request is about
     * @param  bool  $ceiling  Whether the email also has its ceiling across addresses; only an endpoint that checks a secret needs one
     */
    public function guess(Request $request, string $scope, ?string $email = null, bool $ceiling = true): void
    {
        $limits = (array) config('rckeep.throttle');

        $this->limit($request, $scope, '', $limits['address']);

        if ($email === null) {
            return;
        }

        $base = $this->emailBase($scope, $email);
        $own = $this->limit($request, $scope, "$base.", $limits['email_address']);

        if ($ceiling && $this->crowded($base, $own['count'], $limits['email'])) {
            $this->refuse($own['wait']);
        }
    }

    /**
     * Counts a request that proved nothing the service made, against the networks it came from. A request that proves a
     * handle, a challenge or a grant, none of which can be guessed, is never counted here.
     *
     * @param  Request  $request  The request, for its address
     * @param  string  $scope  The family of endpoints that share the limit
     */
    public function failed(Request $request, string $scope): void
    {
        $this->limit($request, $scope, '', (array) config('rckeep.throttle.failed'));
    }

    /**
     * Runs a call that needs a grant or a challenge. A request that proves one is never refused for what others did from its
     * address; only one that proves none is counted against it.
     *
     * @template T
     *
     * @param  Request  $request  The request, for its address
     * @param  string  $scope  The family of endpoints that share the limit
     * @param  string  $refusal  The error the call refuses with when nothing was proved
     * @param  callable(): T  $call  What the endpoint does
     * @return T What the call returned
     */
    public function guarded(Request $request, string $scope, string $refusal, callable $call): mixed
    {
        try {
            return $call();
        } catch (ApiException $e) {
            if ($e->error === $refusal) {
                $this->failed($request, $scope);
            }

            throw $e;
        }
    }

    /**
     * Counts one mail asked for an address and purpose. A network that asked for too many is refused; when others did, a
     * registration is told so without being refused, because nobody proved anything yet and the refusal would tell what others asked.
     *
     * @param  Request  $request  The request, for its address
     * @param  string  $purpose  register, login or recover
     * @param  string  $email  The normalised address
     * @return bool Whether the mail may be sent
     */
    public function mail(Request $request, string $purpose, string $email): bool
    {
        $limits = (array) config('rckeep.mails');
        $register = $purpose === 'register';
        $base = $this->emailBase("mail:$purpose", $email);
        $network = $this->key("mail:$purpose:network", (string) array_last($this->networksOf($request)));

        $own = $this->count("$base.$network", self::HOUR);

        if ($own['count'] > $limits['own']) {
            $this->refuse($own['wait']);
        }

        if ($register) {
            $all = $this->count($network, self::HOUR);

            if ($all['count'] > $limits['network']) {
                $this->refuse($all['wait']);
            }
        }

        if (! $this->crowded($base, $own['count'], ['max' => $limits['shared'], 'reserved' => $limits['reserved'], 'most' => $limits['most'], 'seconds' => self::HOUR])) {
            return true;
        }

        return $register ? false : $this->refuse($own['wait']);
    }

    /**
     * Counts one registration mail among all of the hour, whoever they go to. Every address the configuration lets register
     * counts alike, with an account or without, or what is left would show which have one; the others are counted apart, so
     * that they cost the same statements and take nothing.
     *
     * @param  bool  $allowed  Whether the configuration lets the address register
     * @return bool Whether a mail is left
     */
    public function registrationMail(bool $allowed): bool
    {
        return $this->count($this->key('mail:register:total', $allowed ? 'allowed' : 'not allowed'), self::HOUR)['count'] <= (int) config('rckeep.mails.total');
    }

    /**
     * Counts one attempt to prove the current password of a signed-in account; the address does not matter here.
     *
     * @param  string  $accountId  The account
     */
    public function password(string $accountId): void
    {
        $this->hit($this->key('password', $accountId), (array) config('rckeep.throttle.account_password'));
    }

    /**
     * Counts one request of a session to end the others, so a stolen one cannot keep ending its owner's.
     *
     * @param  int  $session  The session's id
     */
    public function logoutOthers(int $session): void
    {
        $this->hit($this->key('logout-others', (string) $session), (array) config('rckeep.throttle.logout_others'));
    }

    /**
     * Starts the count of an account's mails again, as part of replacing its password.
     *
     * @param  Account  $account  The account
     */
    public function forgetMails(Account $account): void
    {
        $this->forgetScopes($account, ['mail:login', 'mail:recover']);
    }

    /**
     * Deletes every counter kept for an account's email, as part of deleting the account.
     *
     * @param  Account  $account  The account going away
     */
    public function forget(Account $account): void
    {
        $this->forgetScopes($account, self::EMAIL_SCOPES);
        $this->deleteBatch('"key" = ?', [$this->prefix().$this->key('password', $account->id)], '"key"');
    }

    /**
     * Deletes one bounded batch of expired counters, skipping any another request is counting, so nothing waits and nothing deadlocks.
     * It runs after the response has left.
     */
    public function prune(): void
    {
        $this->deleteBatch('"expiration" < ?', [now()->getTimestamp()], '"expiration"', self::BATCH);
        // The mailed codes, the decoys that stand behind addresses that cannot register included, are swept the same way.
        $this->deleteBatch('"expires_at" < ?', [now()->toDateTimeString()], '"expires_at"', self::BATCH, table: 'codes', key: 'id');
    }

    /**
     * Counts one hit against every network a request came from, the wider ones more loosely, and refuses past any maximum.
     *
     * @param  Request  $request  The request, for its address
     * @param  string  $scope  What is counted
     * @param  string  $before  What the keys start with, such as an email's
     * @param  array<string, int>  $limit  The `max` of the narrowest network and the window in `seconds`
     * @return array{count: int, wait: int} How many the widest network has made and when its window ends
     */
    private function limit(Request $request, string $scope, string $before, array $limit): array
    {
        $hit = ['count' => 0, 'wait' => 0];

        foreach ($this->networksOf($request) as $index => $network) {
            $hit = $this->hit($before.$this->key("$scope:ip", $network), ['max' => (int) $limit['max'] * self::WIDER ** $index] + $limit);
        }

        return $hit;
    }

    /**
     * Counts one hit, and refuses when the count is past the maximum.
     *
     * @param  string  $key  What is being counted
     * @param  array<string, int>  $limit  The `max` and the window in `seconds`
     * @return array{count: int, wait: int} How many there are, this one included, and the seconds left in the window
     */
    private function hit(string $key, array $limit): array
    {
        $hit = $this->count($key, (int) $limit['seconds']);

        if ($hit['count'] > (int) $limit['max']) {
            $this->refuse($hit['wait']);
        }

        return $hit;
    }

    /**
     * Counts one hit that everybody shares and tells whether there are too many: past `max` only the first `reserved` of a
     * network still pass, and past `most` none.
     *
     * @param  string  $key  What is being counted
     * @param  int  $own  How many the asking network has made, this one included
     * @param  array<string, int>  $limit  `max`, `reserved`, `most` and the window in `seconds`
     * @return bool True when the request must not pass
     */
    private function crowded(string $key, int $own, array $limit): bool
    {
        // A request that does not pass is not counted, or a network could use up what is kept for the others with refused ones.
        $all = $this->count($key, (int) $limit['seconds'], (int) ($own > (int) $limit['reserved'] ? $limit['max'] : $limit['most']))['count'];

        return $all > (int) $limit['most'] || ($all > (int) $limit['max'] && $own > (int) $limit['reserved']);
    }

    /**
     * Counts one hit, so that concurrent requests never see the same count.
     *
     * @param  string  $key  What is being counted
     * @param  int  $seconds  How long the window is
     * @param  int  $upTo  The count past which the hit is no longer added
     * @return array{count: int, wait: int} How many there are, this one included, and the seconds left in the window
     */
    private function count(string $key, int $seconds, int $upTo = PHP_INT_MAX): array
    {
        // After the response, once per request, and also when the request is refused.
        defer(fn () => $this->prune(), 'throttle-prune', always: true);

        $now = now()->getTimestamp();
        $until = $now + $seconds;

        // One statement that counts and says what the count is: no other request can slip between the two, as it could between a check and a hit.
        $counter = DB::selectOne(
            'insert into "'.$this->table().'" ("key", "value", "expiration") values (?, ?, ?)
             on conflict ("key") do update set
               "value" = case when "'.$this->table().'"."expiration" <= ? then ? else (("'.$this->table().'"."value")::bigint + case when ("'.$this->table().'"."value")::bigint > ? then 0 else 1 end)::text end,
               "expiration" = case when "'.$this->table().'"."expiration" <= ? then ? else "'.$this->table().'"."expiration" end
             returning "value", "expiration"',
            [$this->prefix().$key, '1', $until, $now, '1', $upTo, $now, $until],
        );

        return ['count' => (int) $counter->value, 'wait' => max(1, (int) $counter->expiration - $now)];
    }

    /**
     * Refuses a request with the time to wait.
     *
     * @param  int  $wait  The seconds until it is worth asking again
     */
    private function refuse(int $wait): never
    {
        throw new ApiException(429, 'too_many_attempts', headers: ['Retry-After' => (string) $wait]);
    }

    /**
     * Deletes the counters kept for an account's email in some scopes.
     *
     * @param  Account  $account  The account
     * @param  list<string>  $scopes  The scopes
     */
    private function forgetScopes(Account $account, array $scopes): void
    {
        foreach ($scopes as $scope) {
            $base = $this->emailBase($scope, $account->email);
            $like = str_replace(['\\', '%', '_'], ['\\\\', '\\%', '\\_'], $this->prefix().$base).'%';
            $this->deleteBatch('"key" like ? escape \'\\\'', [$like], '"key"');
        }
    }

    /**
     * Makes a key that holds a keyed hash of what it is about and nothing else.
     *
     * @param  string  $scope  What is counted
     * @param  string  $subject  An address, an email or an id
     * @return string The key
     */
    private function key(string $scope, string $subject): string
    {
        return $this->server->mac("throttle:$scope", $subject);
    }

    /**
     * Makes the part of a key that every counter of one email in one scope starts with. Anybody can ask for a registration
     * mail to any variant of an address, so those are counted by the mailbox.
     *
     * @param  string  $scope  What is counted
     * @param  string  $email  The normalised email
     * @return string The prefix, which is also the key of the email-wide counter
     */
    private function emailBase(string $scope, string $email): string
    {
        return $this->key("$scope:email", $scope === 'mail:register' ? Email::mailbox($email) : $email);
    }

    /**
     * Names the networks a client belongs to, narrowest first: the address nginx saw, or for an IPv6 one its /64, because a
     * host owns the whole of it, then the /56 and the /48 that one customer may hold.
     *
     * @param  Request  $request  The request
     * @return list<string> The address, or the blocks as hexadecimal
     */
    private function networksOf(Request $request): array
    {
        $address = (string) $request->ip();
        $packed = filter_var($address, FILTER_VALIDATE_IP, FILTER_FLAG_IPV6) ? inet_pton($address) : false;

        if ($packed === false) {
            return [$address];
        }

        // ::ffff:a.b.c.d is the IPv4 address a.b.c.d reached over IPv6, one client of its own and not a block of 2^64.
        if (str_starts_with($packed, str_repeat("\0", 10)."\xff\xff")) {
            return [(string) inet_ntop(substr($packed, 12))];
        }

        return array_map(fn (int $bytes): string => 'v6:'.bin2hex(substr($packed, 0, $bytes)), [8, 7, 6]);
    }

    /**
     * Names the table the counters live in: the `database` cache's own, where nothing else sweeps them.
     *
     * @return string The table
     */
    private function table(): string
    {
        return (string) config('cache.stores.database.table');
    }

    /**
     * Gives the prefix the cache puts before every key, so the counters sit among the cache's rows as any other.
     *
     * @return string The prefix
     */
    private function prefix(): string
    {
        return (string) config('cache.prefix');
    }

    /**
     * Deletes up to a batch of counters that match a condition, taking only rows nobody else holds.
     *
     * @param  string  $where  The SQL condition on the cache table
     * @param  list<mixed>  $bindings  Its values
     * @param  string  $order  The column the batch is taken in order of
     * @param  int  $limit  The most rows to delete
     * @param  string|null  $table  The table, the cache's own when null
     * @param  string  $key  The column that names a row
     */
    private function deleteBatch(string $where, array $bindings, string $order, int $limit = 500, ?string $table = null, string $key = 'key'): void
    {
        $table = '"'.($table ?? $this->table()).'"';

        // An array is computed once. An IN subquery may run again for every row, taking another batch each time, and the limit then bounds nothing.
        DB::delete("delete from $table where \"$key\" = any(array(select \"$key\" from $table where $where order by $order limit $limit for update skip locked))", $bindings);
    }
}
