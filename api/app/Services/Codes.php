<?php

namespace App\Services;

use App\Mail\CodeMail;
use App\Models\Account;
use App\Models\Code;
use App\Support\Secret;
use App\Support\ServerKey;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Support\Facades\Mail;

/**
 * The eight-digit codes mailed to an address: made, sent after the response, limited in tries and used once.
 * A code belongs to a handle the Mac holds, and is hashed together with the account (or the handle) it is for.
 */
class Codes
{
    /**
     * Wires the pieces a code needs.
     *
     * @param  ServerKey  $server  The pepper codes are hashed under
     * @param  Throttle  $throttle  The limits on mails and on guesses
     */
    public function __construct(
        private readonly ServerKey $server,
        private readonly Throttle $throttle,
    ) {}

    /**
     * Makes a code for an account, stores its hash under a new handle and mails it after the response.
     *
     * @param  string  $purpose  login or recover
     * @param  Account  $account  Whose code it is
     * @return string The handle for the Mac
     */
    public function issueFor(string $purpose, Account $account): string
    {
        $handle = Secret::make();
        $this->store($purpose, $account->email, $handle, $account, []);

        return $handle;
    }

    /**
     * Makes the code row a registration handle will be checked against, and mails the code when the address may register.
     * An address that may not register gets a row too, with a code nobody was sent, so a guess reads and writes one row whoever it is for.
     * The caller defers the whole call.
     *
     * @param  string  $email  The address the code goes to
     * @param  string  $handle  The handle the answer already gave
     * @param  bool  $allowed  Whether the configuration lets the address register, account or not
     * @param  bool  $mail  Whether the address may register and has mails left, so the code is real and goes out
     * @param  array<string, string>  $identity  The identity a pending registration with a provider is for, by its column; none for a plain one
     */
    public function issueRegistration(string $email, string $handle, bool $allowed, bool $mail, array $identity = []): void
    {
        $this->store('register', $email, $handle, null, $identity, mailNow: true, send: $this->throttle->registrationMail($allowed) && $mail);
    }

    /**
     * Finds the live code a handle belongs to, without locking anything, so a caller can lock the account first.
     *
     * @param  string  $purpose  register, login or recover
     * @param  string  $handle  What the Mac sent
     * @return Code|null The code row, or null when there is none
     */
    public function find(string $purpose, string $handle): ?Code
    {
        return $this->live($purpose, $handle)->first();
    }

    /**
     * Spends a code, or counts the guess against it. Call it inside the transaction that does what the code allows,
     * after the account's row is locked: the count is written under that lock and the refusal thrown after the commit.
     *
     * @param  string  $purpose  register, login or recover
     * @param  string  $handle  What the Mac sent
     * @param  string  $guess  The digits the Mac typed
     * @param  Account|null  $account  The locked account it must still be for; null for a registration, which has none
     * @return Code|null The code that was spent, or null when the guess was wrong; one constant write is made then
     */
    public function redeem(string $purpose, string $handle, string $guess, ?Account $account): ?Code
    {
        $row = $this->live($purpose, $handle)
            ->lockForUpdate()
            ->get()
            // The account was locked by what an unverified read said, and the row may say another by now: only the hash is trusted.
            ->first(fn (Code $c): bool => hash_equals($c->code_hash, $this->hash($c, $account, $guess)));

        if ($row === null) {
            // The same one statement whether or not the handle exists, so a stranger's guess says nothing and costs only its own handle's code.
            // A code that has spent its tries is not matched by it, so nothing is written to it any more.
            $this->live($purpose, $handle)->increment('attempts');

            return null;
        }

        $row->update(['used_at' => now()]);

        return $row;
    }

    /**
     * Starts a search for the code of a handle: unused, in time and with tries left.
     *
     * @param  string  $purpose  register, login or recover
     * @param  string  $handle  What the Mac sent
     * @return Builder<Code> The search
     */
    private function live(string $purpose, string $handle): Builder
    {
        return Code::query()
            ->where('purpose', $purpose)
            ->where('handle_hash', Secret::hash('handle', $handle))
            ->whereNull('used_at')
            ->where('expires_at', '>', now())
            ->where('attempts', '<', (int) config('rckeep.code.tries'));
    }

    /**
     * Stores a code and sends it.
     *
     * @param  string  $purpose  register, login or recover
     * @param  string  $email  The address
     * @param  string  $handle  The handle the code belongs to
     * @param  Account|null  $account  Whose code it is, for sign-in and recovery
     * @param  array<string, string>  $identity  The identity a pending registration with a provider is for, by its column
     * @param  bool  $mailNow  Whether to send now because the caller is already deferred
     * @param  bool  $send  Whether the code goes out; one that does not is nothing anybody could type
     */
    private function store(string $purpose, string $email, string $handle, ?Account $account, array $identity, bool $mailNow = false, bool $send = true): void
    {
        $digits = $this->digits();
        $code = new Code($identity + [
            'purpose' => $purpose,
            'email' => $email,
            'account_id' => $account?->id,
            'handle_hash' => Secret::hash('handle', $handle),
            'expires_at' => now()->addSeconds((int) config('rckeep.code.ttl')),
        ]);
        // Digits nobody was sent could still be guessed, and these rows are not limited by the mails.
        $code->code_hash = $this->hash($code, $account, $send ? $digits : Secret::make());
        $code->save();

        if (! $send) {
            return;
        }

        $minutes = intdiv((int) config('rckeep.code.ttl'), 60);
        $deliver = fn () => Mail::to($email)->send(new CodeMail($purpose, $digits, $minutes));

        $mailNow ? $deliver() : defer($deliver);
    }

    /**
     * Draws a code.
     *
     * @return string Eight digits, every one as likely
     */
    protected function digits(): string
    {
        return str_pad((string) random_int(0, 99_999_999), 8, '0', STR_PAD_LEFT);
    }

    /**
     * Hashes a code under the pepper, bound to everything that says what it is for: purpose, address, account, handle,
     * identities and expiry, so a row moved, re-timed or re-handled in the database opens nothing.
     *
     * @param  Code  $code  The code row, with its fields set
     * @param  Account|null  $account  The account it is for, as it stands; null for a registration
     * @param  string  $digits  The eight digits
     * @return string The keyed hash
     */
    private function hash(Code $code, ?Account $account, string $digits): string
    {
        $fields = [$code->purpose, $account?->binding(), $code->handle_hash, $code->google_sub, $code->email, $code->expires_at->getTimestamp(), $digits];

        // Added only when set, so a code for a Google identity is hashed as it always was.
        if ($code->github_id !== null) {
            $fields[] = $code->github_id;
        }

        return $this->server->macOf('code', $fields);
    }
}
