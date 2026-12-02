<?php

namespace Tests\ContractHttp;

use PHPUnit\Framework\Assert;

/**
 * What a Mac does against a running server, with a mail catcher standing in for the owner's mailbox.
 */
final class AccountFlow
{
    /**
     * Binds the flow to a server and to the mail catcher's address.
     *
     * @param  Wire  $wire  The HTTP client
     * @param  string  $mail  A Mailpit's base address, without a trailing slash
     */
    public function __construct(private readonly Wire $wire, private readonly string $mail) {}

    /**
     * Creates an account through the mailed code, the grant and the registration.
     *
     * @param  string  $email  An address the mail catcher receives for
     * @return array<string, mixed> The secrets and the session
     */
    public function register(string $email): array
    {
        $handle = $this->ok('POST', 'auth/register/start', ['email' => $email])['handle'];
        $grant = $this->ok('POST', 'auth/register/verify', ['handle' => $handle, 'code' => $this->mailedCode($email)])['grant'];

        $account = [
            'email' => $email,
            'account_id' => Wire::uuid(),
            'kdf' => ['m' => 262144, 't' => 3, 'p' => 4],
            'auth_key' => $this->bytes(32),
            'password_slot' => $this->bytes(73),
            'rec_auth' => $this->bytes(32),
            'recovery_slot' => $this->bytes(73),
            'phrase_item' => ['id' => Wire::uuid(), 'revision' => 1, 'ciphertext' => $this->bytes(553)],
        ];

        $created = $this->ok('POST', 'auth/register', ['grant' => $grant, 'name' => 'First Mac'] + $account, status: 201);
        Assert::assertSame($account['account_id'], $created['account_id']);

        // The answer was lost: the same request again is accepted as the one that created it.
        $again = $this->ok('POST', 'auth/register', ['grant' => $grant, 'name' => 'First Mac'] + $account, status: 201);
        Assert::assertSame($account['account_id'], $again['account_id']);

        return $account + ['token' => $created['token']];
    }

    /**
     * Signs a second Mac in with the password's key and the mailed code, and checks what it receives.
     *
     * @param  array<string, mixed>  $account  What `register` returned
     */
    public function signInOnAnotherMac(array $account): void
    {
        Assert::assertSame(['kdf' => $account['kdf']], $this->ok('POST', 'auth/params', ['email' => $account['email']]));

        $challenge = $this->ok('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']])['challenge'];
        $opened = $this->ok('POST', 'auth/login/verify', ['challenge' => $challenge, 'code' => $this->mailedCode($account['email'], 2), 'name' => 'Second Mac']);

        Assert::assertSame($account['password_slot'], $opened['password_slot']);
        Assert::assertSame($account['account_id'], $opened['account_id']);
        $this->ok('GET', 'vault', token: $opened['token']);
        $this->ok('POST', 'auth/logout', token: $opened['token']);
        $this->send('GET', 'vault', token: $opened['token'], status: 401);
    }

    /**
     * Writes items with compare-and-swap: create, update, a stale write refused with the current item, a tombstone.
     *
     * @param  array<string, mixed>  $account  What `register` returned
     */
    public function writeTheVault(array $account): void
    {
        $id = Wire::uuid();
        $item = fn (int $revision, bool $deleted = false) => ['kind' => 'storage', 'revision' => $revision, 'deleted' => $deleted, 'ciphertext' => $this->bytes(553)];
        $token = $account['token'];

        $created = $this->send('PUT', "vault/items/$id", $item(1), $token, ['If-None-Match' => '*'], 201);
        $updated = $this->send('PUT', "vault/items/$id", $item(2), $token, ['If-Match' => '1'], 200);
        $stale = $this->send('PUT', "vault/items/$id", $item(3), $token, ['If-Match' => '1'], 412);

        Assert::assertSame($updated['item'], $stale['item']);
        Assert::assertSame(1, $created['item']['revision']);
        $this->send('PUT', 'vault/items/'.Wire::uuid(), $item(1), $token, ['If-None-Match' => '*'], 409);
        $this->send('PUT', "vault/items/$id", $item(3, true), $token, ['If-Match' => '2'], 200);

        $items = $this->ok('GET', 'vault', token: $token)['items'];
        Assert::assertCount(2, $items);
        Assert::assertContains($account['phrase_item']['id'], array_column($items, 'id'));
    }

    /**
     * Changes the password with a session, then forgets it and recovers with the words and a mailed code.
     *
     * @param  array<string, mixed>  $account  What `register` returned
     */
    public function changePasswordAndRecover(array $account): void
    {
        $change = fn (array $over) => $over + [
            'kdf' => ['m' => 262144, 't' => 3, 'p' => 4], 'auth_key' => $this->bytes(32), 'password_slot' => $this->bytes(73),
        ];

        $body = $change(['current_auth_key' => $account['auth_key']]);
        $session = $this->send('PUT', 'account/password', $body, $account['token'], [], 200)['token'];
        $this->send('GET', 'vault', token: $account['token'], status: 401);
        $this->send('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $account['auth_key']], status: 403);

        $challenge = $this->ok('POST', 'auth/recover', ['email' => $account['email'], 'rec_auth' => $account['rec_auth']])['challenge'];
        $recovered = $this->ok('POST', 'auth/recover/verify', ['challenge' => $challenge, 'code' => $this->mailedCode($account['email'], 3)]);
        Assert::assertSame($account['recovery_slot'], $recovered['recovery_slot']);

        $reset = $change(['grant' => $recovered['grant']]);
        $final = $this->send('PUT', 'account/password', $reset, null, [], 200)['token'];
        $this->send('GET', 'vault', token: $session, status: 401);
        $this->send('PUT', 'account/password', $reset, null, [], 403);
        $this->ok('GET', 'vault', token: $final);
        $this->ok('POST', 'auth/login', ['email' => $account['email'], 'auth_key' => $reset['auth_key']]);
    }

    /**
     * Sends a request and asserts a 200 answer.
     *
     * @param  array<string, mixed>|null  $body  The body
     * @return array<string, mixed> The answer's JSON
     */
    private function ok(string $method, string $path, ?array $body = null, ?string $token = null, int $status = 200): array
    {
        return $this->send($method, $path, $body, $token, [], $status);
    }

    /**
     * Sends a request, asserts its status and returns its JSON.
     *
     * @param  array<string, mixed>|null  $body  The body
     * @param  array<string, string>  $headers  Further headers
     * @return array<string, mixed> The answer's JSON
     */
    private function send(string $method, string $path, ?array $body = null, ?string $token = null, array $headers = [], int $status = 200): array
    {
        if ($token !== null) {
            $headers['Authorization'] = "Bearer $token";
        }

        $answer = $this->wire->send($method, $path, $body, $headers);

        Assert::assertSame($status, $answer['status'], "$method $path: ".json_encode($answer['json']));

        return (array) $answer['json'];
    }

    /**
     * Reads the code the catcher received for an address, waiting for the mail that is sent after the response.
     *
     * @param  string  $email  The address
     * @param  int  $count  How many mails to that address should have arrived by now
     * @return string The eight digits of the newest
     */
    private function mailedCode(string $email, int $count = 1): string
    {
        for ($try = 0; $try < 50; $try++) {
            $found = json_decode((string) @file_get_contents($this->mail.'/api/v1/search?query='.urlencode("to:$email")), true);

            if (count($found['messages'] ?? []) >= $count) {
                $message = json_decode((string) file_get_contents($this->mail.'/api/v1/message/'.$found['messages'][0]['ID']), true);
                preg_match('/(?<!\d)(\d{8})(?!\d)/', (string) $message['Text'], $match);

                return $match[1];
            }

            usleep(200_000);
        }

        Assert::fail("No mail for $email reached the catcher.");
    }

    /**
     * Makes random bytes as base64url.
     *
     * @param  int  $length  How many bytes
     * @return string The text
     */
    private function bytes(int $length): string
    {
        return Wire::b64(random_bytes($length));
    }
}
