<?php

namespace App\Http\Controllers;

use App\Exceptions\ApiException;
use App\Http\Requests\VaultItemRequest;
use App\Models\Account;
use App\Models\VaultItem;
use Illuminate\Database\UniqueConstraintViolationException;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;

/**
 * The account's encrypted items, written only against the version they were made from.
 */
class VaultController
{
    /**
     * Lists every item of the account, tombstones included, with whose account it is and how it can be signed in to.
     *
     * @param  Request  $request  An authenticated request
     * @return JsonResponse The account and the items
     */
    public function index(Request $request): JsonResponse
    {
        /** @var Account $account */
        $account = $request->user();

        return response()->json([
            // A Mac that came in through Google or GitHub was never told the address, nor what another Mac changed since.
            'account' => ['email' => $account->email, 'has_password' => $account->hasPassword(), 'google' => $account->google_sub !== null, 'github' => $account->github_id !== null],
            'items' => $account->items()->orderBy('created_at')->orderBy('id')->get()->map->toWire()->all(),
        ]);
    }

    /**
     * Creates an item (`If-None-Match: *`) or replaces one (`If-Match: <revision>`), refusing a stale write with the current item.
     *
     * @param  VaultItemRequest  $request  The item as the Mac writes it
     * @param  string  $uuid  The item's client-made id
     * @return JsonResponse The stored item, or the refusal
     */
    public function put(VaultItemRequest $request, string $uuid): JsonResponse
    {
        if (! Str::isUuid($uuid)) {
            throw new ApiException(404, 'not_found');
        }

        $uuid = strtolower($uuid);

        /** @var Account $account */
        $account = $request->user();
        $create = $request->header('If-None-Match') === '*';
        $from = $this->revisionFrom($request->header('If-Match'));

        if ($create === ($from !== null)) {
            throw new ApiException(422, 'precondition_required');
        }

        $new = $request->integer('revision');

        // Registration stored the words; nothing a Mac does replaces them, and a stolen session must not be able to.
        if ($request->input('kind') === 'phrase' && (! $create || $request->boolean('deleted'))) {
            throw new ApiException(422, 'validation_failed');
        }

        if (! $create && $new <= $from) {
            throw new ApiException(422, 'revision_not_higher');
        }

        // Nothing can be written over the highest revision there is, so no one write gets anywhere near it.
        if ($new - (int) $from > (int) config('rckeep.revision_step')) {
            throw new ApiException(422, 'validation_failed');
        }

        $item = DB::transaction(function () use ($account, $create, $uuid, $from, $request): VaultItem {
            $locked = Account::lockedBySession($account);

            return $create ? $this->create($locked, $uuid, $request) : $this->replace($locked, $uuid, (int) $from, $request);
        });

        return response()->json(['item' => $item->toWire()], $create ? 201 : 200);
    }

    /**
     * Inserts a new item.
     *
     * @param  Account  $account  The account, locked
     * @param  string  $uuid  The item's id
     * @param  VaultItemRequest  $request  The item as the Mac writes it
     * @return VaultItem The new item
     */
    private function create(Account $account, string $uuid, VaultItemRequest $request): VaultItem
    {
        $existing = $this->current($account, $uuid);

        if ($existing !== null) {
            throw $this->conflict($existing);
        }

        if ($account->items()->count() >= (int) config('rckeep.max_items') && ! $this->makeRoom($account, $request->boolean('deleted'))) {
            throw new ApiException(409, 'item_limit');
        }

        try {
            return $account->items()->create($this->attributes($uuid, $request));
        } catch (UniqueConstraintViolationException) {
            // The account's lock is held, so nobody created this very id meanwhile: the one live storage or the one phrase is taken.
            throw new ApiException(409, $request->input('kind') === 'phrase' ? 'phrase_exists' : 'storage_limit');
        }
    }

    /**
     * Gives up the oldest removal of a full account for a live storage, so removals cannot use up every place for good.
     *
     * @param  Account  $account  The account, locked
     * @param  bool  $forRemoval  Whether what needs the place is itself a removal, which gets none
     * @return bool True when there is a place now
     */
    private function makeRoom(Account $account, bool $forRemoval): bool
    {
        $oldest = $forRemoval ? null : $account->items()->where('deleted', true)->orderBy('updated_at')->orderBy('id')->value('id');

        return $oldest !== null && $account->items()->whereKey($oldest)->delete() === 1;
    }

    /**
     * Replaces an item if it is still at the revision the Mac made its change from.
     *
     * @param  Account  $account  The account, locked
     * @param  string  $uuid  The item's id
     * @param  int  $from  The revision the change was made from
     * @param  VaultItemRequest  $request  The item as the Mac writes it
     * @return VaultItem The replaced item
     */
    private function replace(Account $account, string $uuid, int $from, VaultItemRequest $request): VaultItem
    {
        // One conditional statement that hands back the row it wrote: of two writes from the same revision only the first finds it still there.
        try {
            $written = DB::selectOne(
                'update vault_items set revision = ?, deleted = ?, ciphertext = ?, updated_at = ? where account_id = ? and id = ? and revision = ? and kind = ? returning *',
                [$request->integer('revision'), $request->boolean('deleted'), $request->input('ciphertext'), now()->toDateTimeString(), $account->id, $uuid, $from, $request->input('kind')],
            );
        } catch (UniqueConstraintViolationException) {
            // Only bringing a removed storage back to life can collide, with the live one.
            throw new ApiException(409, 'storage_limit');
        }

        if ($written !== null) {
            return VaultItem::query()->newModelInstance()->newFromBuilder((array) $written);
        }

        $item = $this->current($account, $uuid);

        if ($item === null) {
            throw new ApiException(404, 'not_found');
        }

        throw $item->kind === $request->input('kind') ? $this->conflict($item) : new ApiException(422, 'validation_failed');
    }

    /**
     * Reads one of the account's items, fresh from the database.
     *
     * @param  Account  $account  The account
     * @param  string  $uuid  The item's id
     * @return VaultItem|null The item, or null when there is none
     */
    private function current(Account $account, string $uuid): ?VaultItem
    {
        return $account->items()->whereKey($uuid)->first();
    }

    /**
     * Builds the refusal that carries the item as it stands.
     *
     * @param  VaultItem  $item  The current item
     * @return ApiException The 412
     */
    private function conflict(VaultItem $item): ApiException
    {
        return new ApiException(412, 'revision_conflict', ['item' => $item->toWire()]);
    }

    /**
     * Reads the revision out of an `If-Match` header, which may be quoted.
     *
     * @param  string|null  $header  The header's value
     * @return int|null The revision, or null when the header is absent or not a revision
     */
    private function revisionFrom(?string $header): ?int
    {
        $value = trim((string) $header, '" ');

        return ctype_digit($value) && strlen($value) <= 16 && (int) $value <= 9007199254740991 ? (int) $value : null;
    }

    /**
     * Shapes a request into a row.
     *
     * @param  string  $uuid  The item's id
     * @param  VaultItemRequest  $request  The item as the Mac writes it
     * @return array<string, mixed> The columns
     */
    private function attributes(string $uuid, VaultItemRequest $request): array
    {
        return [
            'id' => $uuid,
            'kind' => $request->input('kind'),
            'revision' => $request->integer('revision'),
            'deleted' => $request->boolean('deleted'),
            'ciphertext' => $request->input('ciphertext'),
        ];
    }
}
