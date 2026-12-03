<?php

namespace Tests\Feature;

use App\Models\Account;
use App\Models\VaultItem;
use Illuminate\Support\Str;
use PHPUnit\Framework\Attributes\DataProvider;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * The vault: compare-and-swap writes, tombstones and the one live storage.
 */
class VaultTest extends TestCase
{
    use TalksToTheApi;

    /**
     * Builds an item as a Mac writes it.
     *
     * @param  int  $revision  The revision the Mac names
     * @param  string  $kind  storage or phrase
     * @param  bool  $deleted  Whether it is a tombstone
     * @return array<string, mixed> The body of `PUT vault/items/{uuid}`
     */
    private function item(int $revision = 1, string $kind = 'storage', bool $deleted = false): array
    {
        return ['kind' => $kind, 'revision' => $revision, 'deleted' => $deleted, 'ciphertext' => $this->bytes(553)];
    }

    /**
     * Creates an item with `If-None-Match: *` and checks it was created.
     *
     * @param  string  $token  The session
     * @param  string|null  $id  The item's id, or a new one
     * @param  array<string, mixed>  $item  Members that replace the defaults
     * @return string The item's id
     */
    private function create(string $token, ?string $id = null, array $item = []): string
    {
        $id ??= (string) Str::uuid();
        $this->api('PUT', "vault/items/$id", $item + $this->item(), $token, ['If-None-Match' => '*'])->assertCreated();

        return $id;
    }

    public function test_a_mac_learns_with_the_items_whose_account_it_is_and_how_it_can_be_signed_in_to(): void
    {
        $account = $this->createAccount('owner@example.test');
        $google = $this->createGoogleAccount('owner@gmail.com', 'sub-1');

        $this->api('GET', 'vault', token: $account['token'])->assertOk()
            ->assertJsonPath('account', ['email' => 'owner@example.test', 'has_password' => true, 'google' => false, 'github' => false]);
        $this->api('GET', 'vault', token: $google['token'])->assertOk()
            ->assertJsonPath('account', ['email' => 'owner@gmail.com', 'has_password' => false, 'google' => true, 'github' => false]);

        Account::query()->whereKey($account['account_id'])->update(['google_sub' => 'sub-2']);

        $this->api('GET', 'vault', token: $account['token'])->assertJsonPath('account.google', true);
        $this->api('GET', 'vault')->assertStatus(401);
    }

    public function test_the_vault_of_a_new_account_holds_only_the_phrase_item(): void
    {
        $account = $this->createAccount();

        $items = $this->api('GET', 'vault', token: $account['token'])->assertOk()->json('items');

        $this->assertCount(1, $items);
        $this->assertSame(['id' => $account['phrase_item']['id'], 'kind' => 'phrase', 'revision' => 1, 'deleted' => false, 'ciphertext' => $account['phrase_item']['ciphertext']], $items[0]);
    }

    public function test_creating_an_item_stores_it_and_lists_it(): void
    {
        $account = $this->createAccount();
        $item = $this->item();
        $id = (string) Str::uuid();

        $this->api('PUT', "vault/items/$id", $item, $account['token'], ['If-None-Match' => '*'])
            ->assertCreated()->assertExactJson(['item' => ['id' => $id] + $item]);

        $this->assertContains($id, array_column($this->api('GET', 'vault', token: $account['token'])->json('items'), 'id'));
    }

    public function test_updating_from_the_current_revision_replaces_the_ciphertext(): void
    {
        $account = $this->createAccount();
        $id = $this->create($account['token']);
        $changed = $this->item(2);

        $this->api('PUT', "vault/items/$id", $changed, $account['token'], ['If-Match' => '1'])
            ->assertOk()->assertExactJson(['item' => ['id' => $id] + $changed]);
    }

    public function test_the_revision_may_be_quoted_like_an_etag(): void
    {
        $account = $this->createAccount();
        $id = $this->create($account['token']);

        $this->api('PUT', "vault/items/$id", $this->item(2), $account['token'], ['If-Match' => '"1"'])->assertOk();
    }

    public function test_two_macs_saving_from_the_same_version_the_first_is_kept_and_the_second_gets_the_current_item(): void
    {
        $account = $this->createAccount();
        $id = $this->create($account['token']);
        $first = $this->item(2);
        $second = $this->item(2);

        $this->api('PUT', "vault/items/$id", $first, $account['token'], ['If-Match' => '1'])->assertOk();
        $this->api('PUT', "vault/items/$id", $second, $account['token'], ['If-Match' => '1'])
            ->assertStatus(412)->assertExactJson(['error' => 'revision_conflict', 'item' => ['id' => $id] + $first]);
    }

    public function test_a_stale_write_from_an_older_revision_changes_nothing(): void
    {
        $account = $this->createAccount();
        $id = $this->create($account['token']);
        $this->api('PUT', "vault/items/$id", $this->item(2), $account['token'], ['If-Match' => '1'])->assertOk();
        $current = $this->api('PUT', "vault/items/$id", $this->item(3), $account['token'], ['If-Match' => '2'])->json('item');

        $this->api('PUT', "vault/items/$id", $this->item(9), $account['token'], ['If-Match' => '1'])->assertStatus(412)->assertJsonPath('item', $current);

        $this->assertSame(3, VaultItem::query()->whereKey($id)->sole()->revision);
    }

    public function test_the_new_revision_must_be_higher_than_the_one_it_was_made_from(): void
    {
        $account = $this->createAccount();
        $id = $this->create($account['token'], item: $this->item(5));

        $this->api('PUT', "vault/items/$id", $this->item(5), $account['token'], ['If-Match' => '5'])->assertStatus(422)->assertExactJson(['error' => 'revision_not_higher']);
        $this->api('PUT', "vault/items/$id", $this->item(3), $account['token'], ['If-Match' => '5'])->assertStatus(422);
    }

    public function test_a_revision_may_jump(): void
    {
        $account = $this->createAccount();
        $id = $this->create($account['token']);

        $this->api('PUT', "vault/items/$id", $this->item(40), $account['token'], ['If-Match' => '1'])->assertOk();
    }

    public function test_creating_an_item_that_exists_answers_with_the_current_one(): void
    {
        $account = $this->createAccount();
        $id = (string) Str::uuid();
        $item = $this->item();
        $this->api('PUT', "vault/items/$id", $item, $account['token'], ['If-None-Match' => '*'])->assertCreated();

        $this->api('PUT', "vault/items/$id", $this->item(), $account['token'], ['If-None-Match' => '*'])
            ->assertStatus(412)->assertJsonPath('item.ciphertext', $item['ciphertext']);
    }

    public function test_updating_an_item_that_is_not_there_is_not_found(): void
    {
        $account = $this->createAccount();

        $this->api('PUT', 'vault/items/'.Str::uuid(), $this->item(2), $account['token'], ['If-Match' => '1'])->assertStatus(404)->assertExactJson(['error' => 'not_found']);
    }

    public function test_a_write_needs_exactly_one_precondition(): void
    {
        $account = $this->createAccount();
        $id = (string) Str::uuid();

        $this->api('PUT', "vault/items/$id", $this->item(), $account['token'])->assertStatus(422)->assertExactJson(['error' => 'precondition_required']);
        $this->api('PUT', "vault/items/$id", $this->item(), $account['token'], ['If-None-Match' => '*', 'If-Match' => '1'])->assertStatus(422);
        $this->api('PUT', "vault/items/$id", $this->item(), $account['token'], ['If-Match' => 'abc'])->assertStatus(422);
    }

    public function test_a_removal_is_a_tombstone_item_not_a_missing_row(): void
    {
        $account = $this->createAccount();
        $id = $this->create($account['token']);

        $this->api('PUT', "vault/items/$id", $this->item(2, deleted: true), $account['token'], ['If-Match' => '1'])->assertOk()->assertJsonPath('item.deleted', true);

        $listed = collect($this->api('GET', 'vault', token: $account['token'])->json('items'))->firstWhere('id', $id);
        $this->assertTrue($listed['deleted']);
    }

    public function test_the_phrase_item_is_never_written_again_after_registration(): void
    {
        $account = $this->createAccount();
        $id = $account['phrase_item']['id'];

        $this->api('PUT', "vault/items/$id", $this->item(2, 'phrase'), $account['token'], ['If-Match' => '1'])->assertStatus(422)->assertExactJson(['error' => 'validation_failed']);
        $this->api('PUT', "vault/items/$id", $this->item(2, 'phrase', true), $account['token'], ['If-Match' => '1'])->assertStatus(422);
        $this->api('PUT', "vault/items/$id", $this->item(1, 'phrase', true), $account['token'], ['If-None-Match' => '*'])->assertStatus(422);
        $this->api('PUT', "vault/items/$id", $this->item(2), $account['token'], ['If-Match' => '1'])->assertStatus(422);

        $kept = collect($this->api('GET', 'vault', token: $account['token'])->json('items'))->firstWhere('id', $id);
        $this->assertSame([1, false, $account['phrase_item']['ciphertext']], [$kept['revision'], $kept['deleted'], $kept['ciphertext']]);
    }

    public function test_one_write_cannot_put_an_item_out_of_reach_of_the_next(): void
    {
        $account = $this->createAccount();
        $id = (string) Str::uuid();
        $step = 1_000_000;
        $this->assertSame($step, config('rckeep.revision_step'));

        $this->api('PUT', "vault/items/$id", $this->item($step + 1), $account['token'], ['If-None-Match' => '*'])->assertStatus(422)->assertExactJson(['error' => 'validation_failed']);
        $this->api('PUT', "vault/items/$id", $this->item($step), $account['token'], ['If-None-Match' => '*'])->assertCreated();
        $this->api('PUT', "vault/items/$id", $this->item(2 * $step + 1), $account['token'], ['If-Match' => (string) $step])->assertStatus(422)->assertExactJson(['error' => 'validation_failed']);
        $this->api('PUT', "vault/items/$id", $this->item(9007199254740991), $account['token'], ['If-Match' => (string) $step])->assertStatus(422);
        // As after a restored backup: the Mac held a much later revision than the one served.
        $this->api('PUT', "vault/items/$id", $this->item(2 * $step), $account['token'], ['If-Match' => (string) $step])->assertOk();
    }

    public function test_removals_cannot_use_up_the_places_for_storages(): void
    {
        $account = $this->createAccount();
        config(['rckeep.max_items' => 4]);
        $removed = array_map(function () use ($account) {
            $id = (string) Str::uuid();
            $this->travel(1)->seconds();
            $this->api('PUT', "vault/items/$id", $this->item(1, deleted: true), $account['token'], ['If-None-Match' => '*'])->assertCreated();

            return $id;
        }, range(1, 3));

        $this->api('PUT', 'vault/items/'.Str::uuid(), $this->item(1, deleted: true), $account['token'], ['If-None-Match' => '*'])->assertStatus(409)->assertExactJson(['error' => 'item_limit']);
        $this->create($account['token']);

        $left = VaultItem::query()->where('account_id', $account['account_id'])->get();
        $this->assertCount(4, $left);
        $this->assertNotContains($removed[0], $left->pluck('id')->all());
        $this->assertContains($removed[1], $left->pluck('id')->all());
        $this->assertContains($account['phrase_item']['id'], $left->pluck('id')->all());

        config(['rckeep.max_items' => 1]);
        $other = $this->createAccount('other@example.test');
        $this->api('PUT', 'vault/items/'.Str::uuid(), $this->item(), $other['token'], ['If-None-Match' => '*'])->assertStatus(409)->assertExactJson(['error' => 'item_limit']);
    }

    public function test_there_is_only_one_phrase(): void
    {
        $account = $this->createAccount();

        $this->api('PUT', 'vault/items/'.Str::uuid(), $this->item(1, 'phrase'), $account['token'], ['If-None-Match' => '*'])
            ->assertStatus(409)->assertExactJson(['error' => 'phrase_exists']);
    }

    public function test_an_item_never_changes_kind(): void
    {
        $account = $this->createAccount();
        $id = $this->create($account['token']);

        $this->api('PUT', "vault/items/$id", $this->item(2, 'phrase'), $account['token'], ['If-Match' => '1'])->assertStatus(422);
    }

    public function test_a_second_live_storage_is_refused_and_a_removed_one_makes_room(): void
    {
        $account = $this->createAccount();
        $first = $this->create($account['token']);

        $this->api('PUT', 'vault/items/'.Str::uuid(), $this->item(), $account['token'], ['If-None-Match' => '*'])
            ->assertStatus(409)->assertExactJson(['error' => 'storage_limit']);

        $this->api('PUT', "vault/items/$first", $this->item(2, deleted: true), $account['token'], ['If-Match' => '1'])->assertOk();
        $second = $this->create($account['token']);
        $this->assertNotSame($first, $second);
    }

    public function test_a_removed_storage_cannot_come_back_beside_a_live_one(): void
    {
        $account = $this->createAccount();
        $first = $this->create($account['token']);
        $this->api('PUT', "vault/items/$first", $this->item(2, deleted: true), $account['token'], ['If-Match' => '1'])->assertOk();
        $this->create($account['token']);

        $this->api('PUT', "vault/items/$first", $this->item(3), $account['token'], ['If-Match' => '2'])->assertStatus(409)->assertExactJson(['error' => 'storage_limit']);
    }

    public function test_a_tombstone_may_be_created_beside_a_live_storage(): void
    {
        $account = $this->createAccount();
        $this->create($account['token']);

        $this->create($account['token'], item: $this->item(1, deleted: true));
        $this->create($account['token'], item: $this->item(1, deleted: true));

        $this->assertSame(3, VaultItem::query()->where('kind', 'storage')->count());
    }

    public function test_a_save_after_a_restore_goes_above_both_revisions(): void
    {
        $account = $this->createAccount();
        $id = $this->create($account['token'], item: $this->item(4));
        // The server was restored from a backup that still had revision 4; this Mac holds revision 7.
        $mine = $this->item(8);

        $this->api('PUT', "vault/items/$id", $mine, $account['token'], ['If-Match' => '4'])->assertOk()->assertJsonPath('item.revision', 8);
    }

    public function test_an_item_missing_after_a_restore_can_be_created_again_under_the_same_id(): void
    {
        $account = $this->createAccount();
        $id = (string) Str::uuid();

        $this->api('PUT', "vault/items/$id", $this->item(6), $account['token'], ['If-None-Match' => '*'])->assertCreated()->assertJsonPath('item.revision', 6);
    }

    public function test_an_items_ciphertext_is_stored_as_sent_and_never_looked_into(): void
    {
        $account = $this->createAccount();
        $item = $this->item();
        $id = $this->create($account['token'], item: $item);

        $this->assertSame($item['ciphertext'], VaultItem::query()->whereKey($id)->sole()->ciphertext);
    }

    public function test_the_items_of_one_account_are_invisible_and_untouchable_to_another(): void
    {
        $mine = $this->createAccount('mine@example.test');
        $yours = $this->createAccount('yours@example.test');
        $id = $this->create($mine['token']);

        $this->assertNotContains($id, array_column($this->api('GET', 'vault', token: $yours['token'])->json('items'), 'id'));
        $this->api('PUT', "vault/items/$id", $this->item(2), $yours['token'], ['If-Match' => '1'])->assertStatus(404);
        $this->assertSame(1, VaultItem::query()->whereKey($id)->sole()->revision);
    }

    public function test_two_accounts_may_each_hold_an_item_under_the_same_client_made_id(): void
    {
        $mine = $this->createAccount('mine@example.test');
        $yours = $this->createAccount('yours@example.test');
        $id = $this->create($mine['token']);

        $this->api('PUT', "vault/items/$id", $this->item(), $yours['token'], ['If-None-Match' => '*'])->assertCreated();
    }

    public function test_an_item_that_is_not_a_uuid_is_not_found(): void
    {
        $account = $this->createAccount();

        $this->api('PUT', 'vault/items/not-a-uuid', $this->item(), $account['token'], ['If-None-Match' => '*'])->assertStatus(404);
    }

    public function test_malformed_items_are_refused(): void
    {
        $account = $this->createAccount();
        $id = (string) Str::uuid();
        $headers = ['If-None-Match' => '*'];

        $this->api('PUT', "vault/items/$id", ['ciphertext' => 'x'] + $this->item(), $account['token'], $headers)->assertStatus(422);
        $this->api('PUT', "vault/items/$id", ['kind' => 'other'] + $this->item(), $account['token'], $headers)->assertStatus(422);
        $this->api('PUT', "vault/items/$id", ['revision' => 0] + $this->item(), $account['token'], $headers)->assertStatus(422);
        $this->api('PUT', "vault/items/$id", ['ciphertext' => $this->bytes(70000)] + $this->item(), $account['token'], $headers)->assertStatus(422);
        $this->api('PUT', "vault/items/$id", ['ciphertext' => 'AA=='] + $this->item(), $account['token'], $headers)->assertStatus(422);
    }

    public function test_a_vault_holds_a_bounded_number_of_items(): void
    {
        config(['rckeep.max_items' => 3]);
        $account = $this->createAccount();
        $this->create($account['token'], item: $this->item(1, deleted: true));
        $this->create($account['token'], item: $this->item(1, deleted: true));

        $this->api('PUT', 'vault/items/'.Str::uuid(), $this->item(1, deleted: true), $account['token'], ['If-None-Match' => '*'])
            ->assertStatus(409)->assertExactJson(['error' => 'item_limit']);
    }

    /**
     * Lists the members of an item a client must always send.
     *
     * @return array<string, array{0: string}> The member
     */
    public static function requiredMembers(): array
    {
        return ['kind' => ['kind'], 'revision' => ['revision'], 'deleted' => ['deleted'], 'ciphertext' => ['ciphertext']];
    }

    #[DataProvider('requiredMembers')]
    public function test_an_item_without_a_member_is_refused_with_422_and_never_a_server_error(string $member): void
    {
        $account = $this->createAccount();
        $item = $this->item();
        unset($item[$member]);

        $this->api('PUT', 'vault/items/'.Str::uuid(), $item, $account['token'], ['If-None-Match' => '*'])->assertStatus(422)->assertExactJson(['error' => 'validation_failed']);
    }

    public function test_a_ciphertext_of_41_to_65536_bytes_is_taken_and_one_byte_either_side_is_refused(): void
    {
        $account = $this->createAccount();
        $headers = ['If-None-Match' => '*'];

        foreach ([40 => 422, 41 => 201, 65536 => 201, 65537 => 422] as $bytes => $status) {
            $this->api('PUT', 'vault/items/'.Str::uuid(), ['ciphertext' => $this->bytes($bytes)] + $this->item(deleted: true), $account['token'], $headers)->assertStatus($status);
        }
    }

    public function test_a_revision_up_to_the_largest_integer_a_mac_can_hold_is_taken_and_the_next_is_refused(): void
    {
        $account = $this->createAccount();

        $id = $this->create($account['token']);
        VaultItem::query()->whereKey($id)->update(['revision' => 9007199254740990]);

        $this->api('PUT', "vault/items/$id", $this->item(9007199254740991), $account['token'], ['If-Match' => '9007199254740990'])->assertOk()->assertJsonPath('item.revision', 9007199254740991);
        $this->api('PUT', "vault/items/$id", $this->item(9007199254740992), $account['token'], ['If-Match' => '9007199254740991'])->assertStatus(422)->assertExactJson(['error' => 'validation_failed']);
    }

    public function test_an_if_match_up_to_the_largest_integer_a_mac_can_hold_names_a_revision_and_the_next_does_not(): void
    {
        $account = $this->createAccount();
        $id = (string) Str::uuid();

        // Nothing can be higher than the largest revision, so a precondition that names it is read and then refused for that.
        $this->api('PUT', "vault/items/$id", $this->item(), $account['token'], ['If-Match' => '9007199254740991'])->assertStatus(422)->assertExactJson(['error' => 'revision_not_higher']);
        $this->api('PUT', "vault/items/$id", $this->item(), $account['token'], ['If-Match' => '9007199254740992'])->assertStatus(422)->assertExactJson(['error' => 'precondition_required']);
        $this->api('PUT', "vault/items/$id", $this->item(), $account['token'], ['If-Match' => '10000000000000000'])->assertStatus(422)->assertExactJson(['error' => 'precondition_required']);
    }

    public function test_creating_an_item_that_exists_is_a_412_even_when_the_vault_is_full(): void
    {
        config(['rckeep.max_items' => 2]);
        $account = $this->createAccount();
        $id = $this->create($account['token']);

        $this->api('PUT', "vault/items/$id", $this->item(), $account['token'], ['If-None-Match' => '*'])->assertStatus(412)->assertJsonPath('item.id', $id);
    }
}
