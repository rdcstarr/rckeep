<?php

namespace App\Services;

use App\Exceptions\ApiException;
use App\Models\Account;
use App\Models\GoogleChallenge;
use App\Support\B64;
use App\Support\Provider;
use App\Support\Secret;
use App\Support\ServerKey;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Support\Carbon;
use Illuminate\Support\Facades\DB;

/**
 * The life of a sign-in challenge, Google's or GitHub's: made for a known identity, answered or denied by a signed-in Mac, claimed once by the new Mac.
 * Every change of state happens under the account's row lock and then the challenge's, so of two answers the first counts.
 */
class Approvals
{
    /**
     * Wires the pieces an approval needs.
     *
     * @param  Verifiers  $verifiers  The keyed hash of the proof
     * @param  Accounts  $accounts  Reads the recovery slot
     * @param  ServerKey  $server  Seals the wrapped key an answer carries while it waits
     */
    public function __construct(
        private readonly Verifiers $verifiers,
        private readonly Accounts $accounts,
        private readonly ServerKey $server,
    ) {}

    /**
     * Opens a challenge for an account whose identity at a provider was just proven, if that identity is still the one connected.
     *
     * @param  Account  $account  The account the identity is connected to
     * @param  string  $name  The new Mac's name
     * @param  Provider  $provider  The provider that proved the identity
     * @return array{challenge: string, secret: string, expires_in: int} What the new Mac keeps
     */
    public function open(Account $account, string $name, Provider $provider): array
    {
        return DB::transaction(function () use ($account, $name, $provider): array {
            $locked = Account::locked($account->id);
            $column = $provider->column();

            if ($locked === null || $locked->$column === null || $locked->$column !== $account->$column) {
                throw new ApiException(403, 'invalid_challenge');
            }

            // Ended challenges stay an hour past their end so the new Mac can still be told why.
            GoogleChallenge::query()->where('expires_at', '<', now()->subHour())->delete();

            // Those denied or failed count until their time is up, or denying one would only make room for the next.
            $open = GoogleChallenge::query()->where('account_id', $locked->id)->where('expires_at', '>', now());

            if ($open->count() >= (int) config('rckeep.approval.open')) {
                $wait = (int) ceil(now()->diffInSeconds(Carbon::parse($open->min('expires_at'))));

                throw new ApiException(429, 'too_many_attempts', headers: ['Retry-After' => (string) $wait]);
            }

            $secret = Secret::make();
            $challenge = new GoogleChallenge([
                'secret_hash' => Secret::hash('challenge', $secret),
                'account_id' => $locked->id,
                $column => $locked->$column,
                'mac_name' => $name,
                'state' => 'waiting',
                'expires_at' => now()->addSeconds((int) config('rckeep.approval.ttl')),
            ]);
            $challenge->id = $challenge->newUniqueId();
            $challenge->seal = $this->seal($challenge, $locked);
            $challenge->save();

            return ['challenge' => $challenge->id, 'secret' => $secret, 'expires_in' => (int) config('rckeep.approval.ttl')];
        });
    }

    /**
     * Lists, until their time is up, what an account's signed-in Macs can answer, what was answered, what the new Mac then took, and what ended on its last wrong try.
     *
     * @param  Account  $account  The signed-in account
     * @return array<int, array<string, mixed>> The challenges, those that can be answered first, then oldest first
     */
    public function waiting(Account $account): array
    {
        $session = $account->currentAccessToken()->getKey();

        return $this->held(GoogleChallenge::query(), $account)
            ->where(fn (Builder $query) => $query->whereIn('state', ['waiting', 'answered'])->orWhereIn('ended_reason', ['failed', 'taken']))
            ->where('expires_at', '>', now())
            ->orderByRaw("state = 'waiting' desc")
            ->oldest()
            ->get()
            ->map(fn (GoogleChallenge $c): array => [
                'id' => $c->id,
                'state' => $c->ended_reason ?? $c->state,
                'name' => $c->mac_name,
                'created_at' => $c->created_at->toIso8601String(),
                'expires_at' => $c->expires_at->toIso8601String(),
                'mismatch' => $c->mismatch,
                'tries_left' => $this->triesLeft($c),
                'answered_here' => $c->answered_by !== null && $c->answered_by === $session,
            ])
            ->values()
            ->all();
    }

    /**
     * Records a signed-in Mac's answer, only while the challenge is waiting.
     *
     * @param  Account  $caller  The answering account, with its session
     * @param  string  $id  The challenge's id, lower case
     * @param  string  $ciphertext  The account key wrapped under the six words
     * @param  string  $proofHash  The hash of the proof the words give, as the new Mac will send it
     */
    public function answer(Account $caller, string $id, string $ciphertext, string $proofHash): void
    {
        DB::transaction(function () use ($caller, $id, $ciphertext, $proofHash): void {
            $account = Account::lockedBySession($caller);
            $challenge = $this->lockWaiting($account, $id);

            $challenge->update([
                'state' => 'answered',
                'ciphertext' => $this->server->seal($ciphertext, "approval:$challenge->id"),
                'proof_hash' => $this->verifiers->make('approval', $challenge->id, $proofHash),
                'mismatch' => false,
                'answered_by' => $caller->currentAccessToken()->getKey(),
            ]);
        });
    }

    /**
     * Records a signed-in Mac's denial, only while the challenge is waiting.
     *
     * @param  Account  $caller  The denying account, with its session
     * @param  string  $id  The challenge's id, lower case
     */
    public function deny(Account $caller, string $id): void
    {
        DB::transaction(function () use ($caller, $id): void {
            $account = Account::lockedBySession($caller);

            $this->lockWaiting($account, $id)->update(['state' => 'ended', 'ended_reason' => 'denied']);
        });
    }

    /**
     * Answers the new Mac's question: still waiting, ended, or approved and handed over once.
     *
     * @param  string  $id  The challenge's id
     * @param  string  $secret  The new Mac's secret
     * @param  string  $apprAuth  The proof the six words give
     * @return array<string, mixed> The state, and on approval the ciphertext, the session and the account
     */
    public function result(string $id, string $secret, string $apprAuth): array
    {
        return DB::transaction(function () use ($id, $secret, $apprAuth): array {
            [$account, $challenge] = $this->claim($id, $secret);

            if ($challenge->state === 'ended') {
                return ['state' => 'ended', 'reason' => $challenge->ended_reason];
            }

            if ($challenge->state === 'waiting') {
                return $this->waitingAnswer($challenge);
            }

            $proof = $this->verifiers->make('approval', $challenge->id, B64::encode(hash('sha256', (string) B64::decode($apprAuth), true)));

            if (! hash_equals((string) $challenge->proof_hash, $proof)) {
                return $this->mismatch($challenge);
            }

            $ciphertext = $this->server->open((string) $challenge->ciphertext, "approval:$challenge->id");
            // Kept, emptied, until its time is up: the approving Mac learns from it that the new one is in.
            $challenge->update(['state' => 'ended', 'ended_reason' => 'taken', 'ciphertext' => null, 'proof_hash' => null]);

            return [
                'state' => 'approved',
                'ciphertext' => $ciphertext,
                'token' => $account->startSession($challenge->mac_name),
                'account_id' => $account->id,
            ];
        });
    }

    /**
     * Opens a challenge with the account's 24 words instead of an approval, once.
     *
     * @param  string  $id  The challenge's id
     * @param  string  $secret  The new Mac's secret
     * @param  string  $recAuth  The key the 24 words give
     * @return array<string, mixed> The account id, the recovery slot and a session
     */
    public function recover(string $id, string $secret, string $recAuth): array
    {
        // A wrong key is counted inside the transaction and refused after it, so the count is not rolled back.
        $opened = DB::transaction(function () use ($id, $secret, $recAuth): ?array {
            [$account, $challenge] = $this->claim($id, $secret);

            if ($challenge->state === 'ended') {
                throw new ApiException(403, 'invalid_challenge');
            }

            // An answer that waits to be taken stays: the 24 words are another way in.
            if (! $this->verifiers->recovery($account, $recAuth)) {
                $this->countFailure($challenge, [], mismatch: false);

                return null;
            }

            $challenge->delete();

            return [
                'account_id' => $account->id,
                'recovery_slot' => $this->accounts->recoverySlot($account),
                'token' => $account->startSession($challenge->mac_name),
            ];
        });

        return $opened ?? throw new ApiException(403, 'invalid_credentials');
    }

    /**
     * Locks the account the challenge is for, then the challenge; refuses one made for another identity and ends one whose time has run out.
     *
     * @param  string  $id  The challenge's id
     * @param  string  $secret  The new Mac's secret
     * @return array{0: Account, 1: GoogleChallenge} The locked account and the locked challenge
     */
    private function claim(string $id, string $secret): array
    {
        // Read without a lock only to learn whose lock to take first.
        $accountId = GoogleChallenge::query()->whereKey($id)->value('account_id');
        $account = $accountId === null ? null : Account::locked($accountId);
        $challenge = $account === null ? null : GoogleChallenge::query()->whereKey($id)->where('account_id', $account->id)->lockForUpdate()->first();

        if ($challenge === null || ! $this->sealed($challenge, $account) || ! hash_equals($challenge->secret_hash, Secret::hash('challenge', $secret))) {
            throw new ApiException(403, 'invalid_challenge');
        }

        // Taken once, it opens nothing again.
        if ($challenge->ended_reason === 'taken') {
            throw new ApiException(403, 'invalid_challenge');
        }

        // The refusal rolls the transaction back, so deleting the row here would never stick; it is refused for as long as it lives.
        if (! $this->connected($challenge, $account)) {
            throw new ApiException(403, 'invalid_challenge');
        }

        if ($challenge->state !== 'ended' && $challenge->expires_at->isPast()) {
            $challenge->update(['state' => 'ended', 'ended_reason' => 'expired', 'ciphertext' => null, 'proof_hash' => null]);
        }

        return [$account, $challenge];
    }

    /**
     * Finds the challenge a signed-in Mac answers, which must be its own account's, live and still waiting.
     *
     * @param  Account  $account  The answering account, locked
     * @param  string  $id  The challenge's id
     * @return GoogleChallenge The locked challenge
     */
    private function lockWaiting(Account $account, string $id): GoogleChallenge
    {
        $challenge = $this->held(GoogleChallenge::query()->whereKey($id), $account)
            ->where('expires_at', '>', now())
            ->lockForUpdate()
            ->first();

        // One that failed its five tries has no answer to be late for, and one that was taken is over.
        if ($challenge === null || ! $this->sealed($challenge, $account) || in_array($challenge->ended_reason, ['failed', 'taken'], true)) {
            throw new ApiException(404, 'not_found');
        }

        if ($challenge->state !== 'waiting') {
            throw new ApiException(409, 'already_answered');
        }

        return $challenge;
    }

    /**
     * Limits a search to the account's challenges whose own identity the account still has.
     *
     * @param  Builder<GoogleChallenge>  $query  The search
     * @param  Account  $account  The account
     * @return Builder<GoogleChallenge> The search, narrowed
     */
    private function held(Builder $query, Account $account): Builder
    {
        // In SQL a null on either side matches nothing, as it must: `where($column, null)` would read as `IS NULL` and match every
        // challenge of the other provider.
        return $query->where('account_id', $account->id)->where(fn (Builder $either) => $either
            ->whereRaw('google_sub = ?', [$account->google_sub])
            ->orWhereRaw('github_id = ?', [$account->github_id]));
    }

    /**
     * Tells whether the identity a challenge was made for is still the one connected to its account, at the provider it names.
     *
     * @param  GoogleChallenge  $challenge  A challenge row
     * @param  Account  $account  The account it names, locked
     * @return bool True when the challenge's own identity is set and is the account's
     */
    private function connected(GoogleChallenge $challenge, Account $account): bool
    {
        // Comparing the two columns alone would let a GitHub challenge, whose google_sub is null, match any account without Google.
        return ($challenge->google_sub !== null && $challenge->google_sub === $account->google_sub)
            || ($challenge->github_id !== null && $challenge->github_id === $account->github_id);
    }

    /**
     * Tells whether a challenge is still what the service made, for the account as it stands.
     *
     * @param  GoogleChallenge  $challenge  A challenge row
     * @param  Account  $account  The account it names, locked
     * @return bool True when the seal matches
     */
    private function sealed(GoogleChallenge $challenge, Account $account): bool
    {
        return hash_equals($this->seal($challenge, $account), $challenge->seal);
    }

    /**
     * Makes the seal of what a challenge is for: its secret, account, identity and end.
     *
     * @param  GoogleChallenge  $challenge  The challenge, with its fields set
     * @param  Account  $account  The account it is for
     * @return string The keyed hash
     */
    private function seal(GoogleChallenge $challenge, Account $account): string
    {
        $fields = [$challenge->id, $challenge->secret_hash, $account->binding(), $challenge->google_sub, $challenge->expires_at->getTimestamp()];

        // Added only when set, so a Google challenge is sealed as it always was and one that outlives an update or a rollback still verifies.
        if ($challenge->github_id !== null) {
            $fields[] = $challenge->github_id;
        }

        return $this->server->macOf('challenge-seal', $fields);
    }

    /**
     * Discards a wrong proof: one try spent, the answer gone, back to waiting, or ended on the last.
     *
     * @param  GoogleChallenge  $challenge  The locked challenge
     * @return array<string, mixed> What the new Mac is told
     */
    private function mismatch(GoogleChallenge $challenge): array
    {
        $this->countFailure($challenge, ['state' => 'waiting', 'mismatch' => true, 'ciphertext' => null, 'proof_hash' => null, 'answered_by' => null], mismatch: true);

        return $challenge->state === 'ended'
            ? ['state' => 'ended', 'reason' => $challenge->ended_reason]
            : $this->waitingAnswer($challenge);
    }

    /**
     * Counts a failed proof against the challenge, ends it on the last allowed, and otherwise leaves it as `$kept` says.
     *
     * @param  GoogleChallenge  $challenge  The locked challenge
     * @param  array<string, mixed>  $kept  What else changes when a try is left
     * @param  bool  $mismatch  Whether the six words were what failed, which both Macs say
     */
    private function countFailure(GoogleChallenge $challenge, array $kept, bool $mismatch): void
    {
        $tries = $challenge->tries + 1;

        $challenge->update($tries >= (int) config('rckeep.approval.tries')
            ? ['tries' => $tries, 'state' => 'ended', 'ended_reason' => 'failed', 'ciphertext' => null, 'proof_hash' => null, 'answered_by' => null, 'mismatch' => $mismatch]
            : ['tries' => $tries] + $kept);
    }

    /**
     * Tells the new Mac the challenge still waits.
     *
     * @param  GoogleChallenge  $challenge  The challenge
     * @return array<string, mixed> The waiting state, with whether the last words did not match
     */
    private function waitingAnswer(GoogleChallenge $challenge): array
    {
        return ['state' => 'waiting', 'mismatch' => $challenge->mismatch, 'tries_left' => $this->triesLeft($challenge)];
    }

    /**
     * Counts the failed proofs a challenge still allows.
     *
     * @param  GoogleChallenge  $challenge  The challenge
     * @return int The tries left
     */
    private function triesLeft(GoogleChallenge $challenge): int
    {
        return max(0, (int) config('rckeep.approval.tries') - $challenge->tries);
    }
}
