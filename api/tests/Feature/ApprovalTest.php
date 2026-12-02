<?php

namespace Tests\Feature;

use App\Models\Account;
use App\Models\GoogleChallenge;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Mail;
use Illuminate\Support\Str;
use PHPUnit\Framework\Attributes\DataProvider;
use Tests\Concerns\TalksToTheApi;
use Tests\TestCase;

/**
 * A new Mac approved, denied or opened with the 24 words, and every refusal on the way.
 */
class ApprovalTest extends TestCase
{
    use TalksToTheApi;

    /**
     * Makes an account with Google and opens a challenge for it, as a new Mac does.
     *
     * @return array{0: array<string, mixed>, 1: array<string, string>} The account with its session, and the new Mac's challenge
     */
    private function waiting(): array
    {
        $account = $this->createGoogleAccount('owner@gmail.com', 'google-sub-1');
        $this->standInGoogle();
        $challenge = $this->api('POST', 'auth/google', $this->googleBody())->assertOk()->json();

        return [$account, $challenge];
    }

    /**
     * Asks what became of a challenge, as the new Mac does every two seconds.
     *
     * @param  array<string, string>  $challenge  The challenge and its secret
     * @param  string  $apprAuth  The proof the six words give
     * @return TestResponse The answer
     */
    private function poll(array $challenge, string $apprAuth)
    {
        return $this->api('POST', 'auth/google/result', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'appr_auth' => $apprAuth]);
    }

    /**
     * Answers a challenge from a signed-in Mac.
     *
     * @param  array<string, mixed>  $account  The account and its session
     * @param  array<string, string>  $challenge  The challenge
     * @param  array<string, string>  $words  What `sixWords()` made
     * @param  string|null  $token  Another session to answer with
     * @return TestResponse The answer
     */
    private function answer(array $account, array $challenge, array $words, ?string $token = null)
    {
        return $this->api('PUT', 'auth/approvals/'.$challenge['challenge'], ['ciphertext' => $this->bytes(73), 'proof_hash' => $words['proof_hash']], $token ?? $account['token']);
    }

    public function test_approved_the_new_mac_gets_the_ciphertext_and_a_session_and_the_account(): void
    {
        [$account, $challenge] = $this->waiting();
        $words = $this->sixWords();
        $ciphertext = $this->bytes(73);

        $listed = $this->api('GET', 'auth/approvals', token: $account['token'])->assertOk()->json('approvals');
        $this->assertCount(1, $listed);
        $this->assertSame('New Mac', $listed[0]['name']);
        $this->assertSame($challenge['challenge'], $listed[0]['id']);
        $this->assertNotEmpty($listed[0]['created_at']);

        $this->api('PUT', 'auth/approvals/'.$challenge['challenge'], ['ciphertext' => $ciphertext, 'proof_hash' => $words['proof_hash']], $account['token'])
            ->assertOk()->assertExactJson(['state' => 'answered']);

        $result = $this->poll($challenge, $words['appr_auth'])->assertOk();
        $this->assertSame('approved', $result->json('state'));
        $this->assertSame($ciphertext, $result->json('ciphertext'));
        $this->assertSame($account['account_id'], $result->json('account_id'));
        $this->api('GET', 'vault', token: $result->json('token'))->assertOk();
    }

    public function test_waiting_costs_no_try_and_the_new_mac_is_not_refused_for_asking(): void
    {
        [, $challenge] = $this->waiting();
        $words = $this->sixWords();

        foreach (range(1, 120) as $ignored) {
            $this->poll($challenge, $words['appr_auth'])->assertOk()->assertExactJson(['state' => 'waiting', 'mismatch' => false, 'tries_left' => 5]);
        }

        $this->assertSame(0, GoogleChallenge::query()->sole()->tries);
    }

    public function test_the_secret_is_kept_only_as_a_hash(): void
    {
        [, $challenge] = $this->waiting();

        $this->assertNotSame($challenge['secret'], GoogleChallenge::query()->sole()->secret_hash);
        $this->assertStringNotContainsString($challenge['secret'], json_encode(DB::table('google_challenges')->get()));
    }

    public function test_wrong_words_discard_the_answer_count_one_try_and_both_macs_see_the_mismatch(): void
    {
        [$account, $challenge] = $this->waiting();
        $shown = $this->sixWords();
        $typed = $this->sixWords();
        $this->answer($account, $challenge, $typed)->assertOk();

        $this->poll($challenge, $shown['appr_auth'])->assertOk()->assertExactJson(['state' => 'waiting', 'mismatch' => true, 'tries_left' => 4]);

        $listed = $this->api('GET', 'auth/approvals', token: $account['token'])->json('approvals.0');
        $this->assertTrue($listed['mismatch']);
        $this->assertSame(4, $listed['tries_left']);
        $this->assertNull(GoogleChallenge::query()->sole()->ciphertext);

        $this->answer($account, $challenge, $shown)->assertOk();
        $this->poll($challenge, $shown['appr_auth'])->assertJsonPath('state', 'approved');
    }

    public function test_wrong_words_release_nothing(): void
    {
        [$account, $challenge] = $this->waiting();
        $this->answer($account, $challenge, $this->sixWords())->assertOk();

        $result = $this->poll($challenge, $this->sixWords()['appr_auth'])->assertOk();

        $this->assertSame(['state', 'mismatch', 'tries_left'], array_keys($result->json()));
    }

    public function test_after_the_fifth_wrong_proof_the_challenge_ends_and_the_right_words_are_refused_too(): void
    {
        [$account, $challenge] = $this->waiting();
        $shown = $this->sixWords();

        foreach (range(1, 5) as $ignored) {
            $this->answer($account, $challenge, $this->sixWords())->assertOk();
            $last = $this->poll($challenge, $shown['appr_auth'])->assertOk();
        }

        $last->assertExactJson(['state' => 'ended', 'reason' => 'failed']);
        $this->answer($account, $challenge, $shown)->assertStatus(404);
        $this->poll($challenge, $shown['appr_auth'])->assertExactJson(['state' => 'ended', 'reason' => 'failed']);
    }

    public function test_the_approving_mac_is_told_of_the_fifth_wrong_proof_until_the_request_would_have_ended(): void
    {
        [$account, $challenge] = $this->waiting();
        $shown = $this->sixWords();

        foreach (range(1, 5) as $ignored) {
            $this->answer($account, $challenge, $this->sixWords())->assertOk();
            $this->poll($challenge, $shown['appr_auth'])->assertOk();
        }

        $listed = $this->api('GET', 'auth/approvals', token: $account['token'])->assertOk()->json('approvals');
        $this->assertCount(1, $listed);
        $this->assertSame($challenge['challenge'], $listed[0]['id']);
        $this->assertTrue($listed[0]['mismatch']);
        $this->assertSame('failed', $listed[0]['state']);
        $this->assertSame(0, $listed[0]['tries_left']);
        $this->api('DELETE', 'auth/approvals/'.$challenge['challenge'], token: $account['token'])->assertStatus(404);

        $this->travel(601)->seconds();
        $this->api('GET', 'auth/approvals', token: $account['token'])->assertJsonPath('approvals', []);
    }

    public function test_a_request_that_failed_is_never_listed_to_another_account_nor_once_the_identity_changed(): void
    {
        [$account, $challenge] = $this->waiting();
        $other = $this->createAccount('other@example.test');

        foreach (range(1, 5) as $ignored) {
            $this->answer($account, $challenge, $this->sixWords())->assertOk();
            $this->poll($challenge, $this->sixWords()['appr_auth'])->assertOk();
        }

        $this->api('GET', 'auth/approvals', token: $other['token'])->assertJsonPath('approvals', []);

        $sub = GoogleChallenge::query()->sole()->google_sub;
        Account::query()->whereKey($account['account_id'])->update(['google_sub' => 'another-sub']);
        $this->api('GET', 'auth/approvals', token: $account['token'])->assertJsonPath('approvals', []);

        // The same identity on another account: the challenge stays the account's it was made for.
        Account::query()->whereKey($other['account_id'])->update(['google_sub' => $sub]);
        $this->api('GET', 'auth/approvals', token: $other['token'])->assertJsonPath('approvals', []);
    }

    public function test_a_request_is_listed_with_its_state_until_the_new_mac_has_taken_the_answer(): void
    {
        [$account, $challenge] = $this->waiting();
        $second = $this->makeSession($account['account_id']);
        $words = $this->sixWords();
        $state = fn (string $token): array => array_column($this->api('GET', 'auth/approvals', token: $token)->assertOk()->json('approvals'), 'state');

        $this->assertSame(['waiting'], $state($account['token']));

        $this->answer($account, $challenge, $this->sixWords())->assertOk();
        $this->assertSame(['answered'], $state($account['token']));
        $this->assertSame(['answered'], $state($second));
        $this->api('GET', 'auth/approvals', token: $second)->assertJsonPath('approvals.0.mismatch', false);

        $this->poll($challenge, $words['appr_auth'])->assertJsonPath('state', 'waiting');
        $this->assertSame(['waiting'], $state($account['token']));

        $this->answer($account, $challenge, $words)->assertOk();
        $this->poll($challenge, $words['appr_auth'])->assertJsonPath('state', 'approved');
        $this->assertSame(['taken'], $state($account['token']));
        $this->assertSame(['taken'], $state($second));

        $this->travel(601)->seconds();
        $this->assertSame([], $state($account['token']));
    }

    public function test_a_taken_request_keeps_no_secret_and_is_gone_for_everybody_but_the_list(): void
    {
        [$account, $challenge] = $this->waiting();
        $words = $this->sixWords();
        $this->answer($account, $challenge, $words)->assertOk();
        $this->poll($challenge, $words['appr_auth'])->assertJsonPath('state', 'approved');

        $row = GoogleChallenge::query()->sole();
        $this->assertNull($row->ciphertext);
        $this->assertNull($row->proof_hash);

        $this->poll($challenge, $words['appr_auth'])->assertStatus(403)->assertExactJson(['error' => 'invalid_challenge']);
        $this->api('POST', 'auth/google/recover', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'rec_auth' => $account['rec_auth']])
            ->assertStatus(403)->assertExactJson(['error' => 'invalid_challenge']);
        $this->answer($account, $challenge, $words)->assertStatus(404);
        $this->api('DELETE', 'auth/approvals/'.$challenge['challenge'], token: $account['token'])->assertStatus(404);
        $this->assertSame('taken', GoogleChallenge::query()->sole()->ended_reason);
    }

    public function test_a_request_opened_with_the_24_words_leaves_the_list(): void
    {
        [$account, $challenge] = $this->waiting();
        $this->api('POST', 'auth/google/recover', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'rec_auth' => $account['rec_auth']])->assertOk();

        $this->api('GET', 'auth/approvals', token: $account['token'])->assertJsonPath('approvals', []);
    }

    public function test_another_account_neither_answers_nor_denies_nor_sees_a_request_even_with_the_identity_it_was_made_for(): void
    {
        [$account, $challenge] = $this->waiting();
        $other = $this->createAccount('other@example.test');
        $sub = GoogleChallenge::query()->sole()->google_sub;
        Account::query()->whereKey($account['account_id'])->update(['google_sub' => 'another-sub']);
        Account::query()->whereKey($other['account_id'])->update(['google_sub' => $sub]);

        $this->answer($other, $challenge, $this->sixWords())->assertStatus(404);
        $this->api('DELETE', 'auth/approvals/'.$challenge['challenge'], token: $other['token'])->assertStatus(404);

        GoogleChallenge::query()->update(['state' => 'answered']);
        $this->api('GET', 'auth/approvals', token: $other['token'])->assertJsonPath('approvals', []);
    }

    public function test_each_mac_is_told_whether_the_answer_is_its_own_and_nothing_else_about_whose_it_is(): void
    {
        [$account, $challenge] = $this->waiting();
        $second = $this->makeSession($account['account_id']);
        $words = $this->sixWords();
        $here = fn (string $token): mixed => $this->api('GET', 'auth/approvals', token: $token)->assertOk()->json('approvals.0.answered_here');

        $this->assertFalse($here($account['token']));

        $this->answer($account, $challenge, $this->sixWords())->assertOk();
        $this->assertTrue($here($account['token']));
        $this->assertFalse($here($second));

        // The words did not match: the answer is gone, and with it whose it was.
        $this->poll($challenge, $words['appr_auth'])->assertJsonPath('state', 'waiting');
        $this->assertFalse($here($account['token']));
        $this->assertNull(GoogleChallenge::query()->sole()->answered_by);

        // Wrong 24 words cost a try and leave the answer, and whose it is, alone.
        $this->answer($account, $challenge, $words, $second)->assertOk();
        $this->api('POST', 'auth/google/recover', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'rec_auth' => $this->bytes()])->assertStatus(403);
        $this->assertTrue($here($second));
        $this->assertFalse($here($account['token']));

        $this->poll($challenge, $words['appr_auth'])->assertJsonPath('state', 'approved');
        $this->assertTrue($here($second));
        $this->assertFalse($here($account['token']));
        $this->assertArrayNotHasKey('answered_by', $this->api('GET', 'auth/approvals', token: $second)->json('approvals.0'));
    }

    public function test_the_fifth_wrong_answer_is_nobodys(): void
    {
        [$account, $challenge] = $this->waiting();

        foreach (range(1, 5) as $ignored) {
            $this->answer($account, $challenge, $this->sixWords())->assertOk();
            $this->poll($challenge, $this->sixWords()['appr_auth'])->assertOk();
        }

        $this->assertNull(GoogleChallenge::query()->sole()->answered_by);
    }

    public function test_the_fifth_wrong_24_words_make_an_answered_request_nobodys(): void
    {
        [$account, $challenge] = $this->waiting();
        $this->answer($account, $challenge, $this->sixWords())->assertOk();

        foreach (range(1, 5) as $ignored) {
            $this->api('POST', 'auth/google/recover', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'rec_auth' => $this->bytes()])->assertStatus(403);
        }

        $this->assertNull(GoogleChallenge::query()->sole()->answered_by);
        $this->assertFalse($this->api('GET', 'auth/approvals', token: $account['token'])->json('approvals.0.answered_here'));
    }

    public function test_a_taken_request_is_shown_only_to_its_account_and_identity_and_goes_with_the_sessions(): void
    {
        [$account, $challenge] = $this->waiting();
        $other = $this->createAccount('other@example.test');
        $words = $this->sixWords();
        $this->answer($account, $challenge, $words)->assertOk();
        $this->poll($challenge, $words['appr_auth'])->assertJsonPath('state', 'approved');

        $sub = GoogleChallenge::query()->sole()->google_sub;
        Account::query()->whereKey($account['account_id'])->update(['google_sub' => 'another-sub']);
        Account::query()->whereKey($other['account_id'])->update(['google_sub' => $sub]);
        $this->api('GET', 'auth/approvals', token: $account['token'])->assertJsonPath('approvals', []);
        $this->api('GET', 'auth/approvals', token: $other['token'])->assertJsonPath('approvals', []);

        $this->api('POST', 'auth/logout-others', token: $account['token'])->assertOk();
        $this->assertSame(0, GoogleChallenge::query()->count());
    }

    public function test_taking_an_answer_changes_neither_its_time_nor_its_tries(): void
    {
        [$account, $challenge] = $this->waiting();
        $words = $this->sixWords();
        $this->answer($account, $challenge, $this->sixWords())->assertOk();
        $this->poll($challenge, $words['appr_auth'])->assertJsonPath('state', 'waiting');
        $this->answer($account, $challenge, $words)->assertOk();
        $before = GoogleChallenge::query()->sole()->expires_at->toIso8601String();

        $this->travel(300)->seconds();
        $this->poll($challenge, $words['appr_auth'])->assertJsonPath('state', 'approved');

        $this->assertSame($before, GoogleChallenge::query()->sole()->expires_at->toIso8601String());
        $listed = $this->api('GET', 'auth/approvals', token: $account['token'])->json('approvals.0');
        $this->assertSame(['taken', false, 4], [$listed['state'], $listed['mismatch'], $listed['tries_left']]);
    }

    public function test_a_wrong_proof_leaves_nothing_of_the_answer_in_the_row(): void
    {
        [$account, $challenge] = $this->waiting();
        $shown = $this->sixWords();

        foreach (range(1, 5) as $ignored) {
            $this->answer($account, $challenge, $this->sixWords())->assertOk();
            $this->poll($challenge, $shown['appr_auth'])->assertOk();
            $row = GoogleChallenge::query()->sole();
            $this->assertNull($row->ciphertext);
            $this->assertNull($row->proof_hash);
        }
    }

    public function test_an_answered_request_found_expired_keeps_no_ciphertext(): void
    {
        [$account, $challenge] = $this->waiting();
        $words = $this->sixWords();
        $this->answer($account, $challenge, $words)->assertOk();

        $this->travel(601)->seconds();
        $this->poll($challenge, $words['appr_auth'])->assertExactJson(['state' => 'ended', 'reason' => 'expired']);

        $this->assertNull(GoogleChallenge::query()->sole()->ciphertext);
        $this->assertNull(GoogleChallenge::query()->sole()->proof_hash);
    }

    public function test_wrong_24_words_leave_an_earlier_mismatch_of_the_six_words_said(): void
    {
        [$account, $challenge] = $this->waiting();
        $shown = $this->sixWords();
        $this->answer($account, $challenge, $this->sixWords())->assertOk();
        $this->poll($challenge, $shown['appr_auth'])->assertJsonPath('mismatch', true);

        $this->api('POST', 'auth/google/recover', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'rec_auth' => $this->bytes()])->assertStatus(403);

        $this->api('GET', 'auth/approvals', token: $account['token'])->assertJsonPath('approvals.0.mismatch', true);
    }

    public function test_an_answered_request_leaves_the_list_when_its_time_is_up(): void
    {
        [$account, $challenge] = $this->waiting();
        $this->answer($account, $challenge, $this->sixWords())->assertOk();

        $this->travel(601)->seconds();

        $this->api('GET', 'auth/approvals', token: $account['token'])->assertJsonPath('approvals', []);
    }

    public function test_a_denied_request_is_not_listed(): void
    {
        [$account, $challenge] = $this->waiting();
        $this->api('DELETE', 'auth/approvals/'.$challenge['challenge'], token: $account['token'])->assertOk();

        $this->api('GET', 'auth/approvals', token: $account['token'])->assertJsonPath('approvals', []);
    }

    public function test_a_request_that_can_be_answered_comes_before_one_that_failed(): void
    {
        [$account, $failed] = $this->waiting();

        foreach (range(1, 5) as $ignored) {
            $this->answer($account, $failed, $this->sixWords())->assertOk();
            $this->poll($failed, $this->sixWords()['appr_auth'])->assertOk();
        }

        $this->travel(60)->seconds();
        $first = $this->api('POST', 'auth/google', $this->googleBody())->assertOk()->json('challenge');
        $this->travel(60)->seconds();
        $second = $this->api('POST', 'auth/google', $this->googleBody())->assertOk()->json('challenge');

        $listed = $this->api('GET', 'auth/approvals', token: $account['token'])->assertOk()->json('approvals');
        $this->assertSame([$first, $second, $failed['challenge']], array_column($listed, 'id'));
    }

    public function test_two_macs_answering_the_first_counts_and_the_second_is_told_it_came_too_late(): void
    {
        [$account, $challenge] = $this->waiting();
        $second = $this->makeSession($account['account_id']);
        $words = $this->sixWords();

        $this->answer($account, $challenge, $words)->assertOk();
        $this->answer($account, $challenge, $this->sixWords(), $second)->assertStatus(409)->assertExactJson(['error' => 'already_answered']);
        $this->api('DELETE', 'auth/approvals/'.$challenge['challenge'], token: $second)->assertStatus(409);

        $this->poll($challenge, $words['appr_auth'])->assertJsonPath('state', 'approved');
    }

    public function test_a_denial_after_an_answer_and_an_answer_after_a_denial_are_both_too_late(): void
    {
        [$account, $challenge] = $this->waiting();
        $this->api('DELETE', 'auth/approvals/'.$challenge['challenge'], token: $account['token'])->assertOk()->assertExactJson(['state' => 'denied']);

        $this->answer($account, $challenge, $this->sixWords())->assertStatus(409)->assertExactJson(['error' => 'already_answered']);
        $this->api('DELETE', 'auth/approvals/'.$challenge['challenge'], token: $account['token'])->assertStatus(409);
    }

    public function test_a_denial_ends_the_request_and_nothing_of_the_account_reaches_the_new_mac(): void
    {
        [$account, $challenge] = $this->waiting();
        $words = $this->sixWords();
        $this->api('DELETE', 'auth/approvals/'.$challenge['challenge'], token: $account['token'])->assertOk();

        $this->poll($challenge, $words['appr_auth'])->assertOk()->assertExactJson(['state' => 'ended', 'reason' => 'denied']);
        $this->api('GET', 'auth/approvals', token: $account['token'])->assertJsonPath('approvals', []);
    }

    public function test_an_answer_cannot_be_denied_afterwards_and_a_first_answer_stays(): void
    {
        [$account, $challenge] = $this->waiting();
        $words = $this->sixWords();
        $this->answer($account, $challenge, $words)->assertOk();

        $this->api('DELETE', 'auth/approvals/'.$challenge['challenge'], token: $account['token'])->assertStatus(409);

        $this->poll($challenge, $words['appr_auth'])->assertJsonPath('state', 'approved');
    }

    public function test_after_ten_minutes_the_request_ends_on_both_macs(): void
    {
        [$account, $challenge] = $this->waiting();
        $words = $this->sixWords();
        $this->travel(11)->minutes();

        $this->api('GET', 'auth/approvals', token: $account['token'])->assertJsonPath('approvals', []);
        $this->answer($account, $challenge, $words)->assertStatus(404);
        $this->poll($challenge, $words['appr_auth'])->assertOk()->assertExactJson(['state' => 'ended', 'reason' => 'expired']);
    }

    public function test_an_answer_that_waited_past_ten_minutes_is_not_honoured(): void
    {
        [$account, $challenge] = $this->waiting();
        $words = $this->sixWords();
        $this->answer($account, $challenge, $words)->assertOk();
        $this->travel(11)->minutes();

        $this->poll($challenge, $words['appr_auth'])->assertExactJson(['state' => 'ended', 'reason' => 'expired']);
    }

    public function test_a_session_of_another_account_neither_sees_nor_answers_an_approval(): void
    {
        [$account, $challenge] = $this->waiting();
        $stranger = $this->createAccount('stranger@example.test');

        $this->api('GET', 'auth/approvals', token: $stranger['token'])->assertJsonPath('approvals', []);
        $this->answer($account, $challenge, $this->sixWords(), $stranger['token'])->assertStatus(404)->assertExactJson(['error' => 'not_found']);
        $this->api('DELETE', 'auth/approvals/'.$challenge['challenge'], token: $stranger['token'])->assertStatus(404);
        $this->api('PUT', 'auth/approvals/'.Str::uuid(), ['ciphertext' => $this->bytes(73), 'proof_hash' => $this->bytes()], $stranger['token'])->assertStatus(404);
        $this->assertSame('waiting', GoogleChallenge::query()->sole()->state);
    }

    public function test_the_approval_endpoints_need_a_session(): void
    {
        [, $challenge] = $this->waiting();

        $this->api('GET', 'auth/approvals')->assertStatus(401);
        $this->api('PUT', 'auth/approvals/'.$challenge['challenge'], ['ciphertext' => $this->bytes(73), 'proof_hash' => $this->bytes()])->assertStatus(401);
        $this->api('DELETE', 'auth/approvals/'.$challenge['challenge'])->assertStatus(401);
    }

    public function test_a_challenge_alone_releases_no_slot_item_session_or_key(): void
    {
        [, $challenge] = $this->waiting();

        $result = $this->poll($challenge, $this->sixWords()['appr_auth']);
        $result->assertOk();
        foreach (['ciphertext', 'token', 'account_id', 'recovery_slot', 'password_slot', 'items'] as $member) {
            $this->assertArrayNotHasKey($member, $result->json());
        }

        $this->api('GET', 'vault', token: $challenge['secret'])->assertStatus(401);
        $this->api('POST', 'auth/google/recover', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'rec_auth' => $this->bytes()])->assertStatus(403);
    }

    public function test_the_wrong_secret_or_a_made_up_challenge_is_refused_alike(): void
    {
        [, $challenge] = $this->waiting();
        $words = $this->sixWords();

        $wrong = $this->api('POST', 'auth/google/result', ['challenge' => $challenge['challenge'], 'secret' => $this->bytes(), 'appr_auth' => $words['appr_auth']]);
        $made = $this->api('POST', 'auth/google/result', ['challenge' => (string) Str::uuid(), 'secret' => $challenge['secret'], 'appr_auth' => $words['appr_auth']]);

        $wrong->assertStatus(403)->assertExactJson(['error' => 'invalid_challenge']);
        $this->assertSame($wrong->getContent(), $made->getContent());
    }

    public function test_guessing_challenges_from_one_address_is_throttled_but_polling_a_real_one_is_not(): void
    {
        [, $challenge] = $this->waiting();
        $words = $this->sixWords();

        foreach (range(1, config('rckeep.throttle.failed.max')) as $ignored) {
            $this->api('POST', 'auth/google/result', ['challenge' => (string) Str::uuid(), 'secret' => $this->bytes(), 'appr_auth' => $words['appr_auth']])->assertStatus(403);
        }

        $this->api('POST', 'auth/google/result', ['challenge' => (string) Str::uuid(), 'secret' => $this->bytes(), 'appr_auth' => $words['appr_auth']])->assertStatus(429)->assertHeader('Retry-After');
    }

    public function test_the_24_words_open_the_account_without_a_mailed_code(): void
    {
        [$account, $challenge] = $this->waiting();
        Mail::fake();

        $result = $this->api('POST', 'auth/google/recover', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'rec_auth' => $account['rec_auth']])->assertOk();

        $this->assertSame($account['recovery_slot'], $result->json('recovery_slot'));
        $this->assertSame($account['account_id'], $result->json('account_id'));
        $this->api('GET', 'vault', token: $result->json('token'))->assertOk();
        Mail::assertNothingSent();
        $this->assertSame(0, GoogleChallenge::query()->count());
    }

    public function test_the_24_words_work_once_and_wrong_ones_count_against_the_challenge(): void
    {
        [$account, $challenge] = $this->waiting();
        $body = ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret']];

        $this->api('POST', 'auth/google/recover', $body + ['rec_auth' => $this->bytes()])->assertStatus(403)->assertExactJson(['error' => 'invalid_credentials']);
        $this->assertSame(1, GoogleChallenge::query()->sole()->tries);

        $this->api('POST', 'auth/google/recover', $body + ['rec_auth' => $account['rec_auth']])->assertOk();
        $this->api('POST', 'auth/google/recover', $body + ['rec_auth' => $account['rec_auth']])->assertStatus(403)->assertExactJson(['error' => 'invalid_challenge']);
    }

    public function test_wrong_24_words_cost_a_try_and_say_nothing_of_the_six_words(): void
    {
        [$account, $challenge] = $this->waiting();
        $recover = fn () => $this->api('POST', 'auth/google/recover', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'rec_auth' => $this->bytes()]);

        $recover()->assertStatus(403)->assertExactJson(['error' => 'invalid_credentials']);

        $listed = $this->api('GET', 'auth/approvals', token: $account['token'])->json('approvals.0');
        $this->assertSame(['waiting', false, 4], [$listed['state'], $listed['mismatch'], $listed['tries_left']]);
    }

    public function test_wrong_24_words_do_not_throw_away_an_answer_that_is_waiting_to_be_taken(): void
    {
        [$account, $challenge] = $this->waiting();
        $words = $this->sixWords();
        $this->answer($account, $challenge, $words)->assertOk();

        $this->api('POST', 'auth/google/recover', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'rec_auth' => $this->bytes()])->assertStatus(403);

        $this->api('GET', 'auth/approvals', token: $account['token'])->assertJsonPath('approvals.0.state', 'answered');
        $this->poll($challenge, $words['appr_auth'])->assertJsonPath('state', 'approved');
    }

    public function test_five_wrong_24_words_end_the_request_without_saying_that_the_six_did_not_match(): void
    {
        [$account, $challenge] = $this->waiting();
        $this->answer($account, $challenge, $this->sixWords())->assertOk();

        foreach (range(1, 5) as $ignored) {
            $this->api('POST', 'auth/google/recover', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'rec_auth' => $this->bytes()])->assertStatus(403);
        }

        $listed = $this->api('GET', 'auth/approvals', token: $account['token'])->json('approvals.0');
        $this->assertSame(['failed', false, 0], [$listed['state'], $listed['mismatch'], $listed['tries_left']]);
        $this->assertNull(GoogleChallenge::query()->sole()->ciphertext);
    }

    public function test_five_wrong_24_word_tries_end_the_challenge(): void
    {
        [$account, $challenge] = $this->waiting();
        $body = ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret']];

        foreach (range(1, 5) as $ignored) {
            $this->api('POST', 'auth/google/recover', $body + ['rec_auth' => $this->bytes()])->assertStatus(403);
        }

        $this->api('POST', 'auth/google/recover', $body + ['rec_auth' => $account['rec_auth']])->assertStatus(403)->assertExactJson(['error' => 'invalid_challenge']);
    }

    public function test_the_24_words_of_another_account_do_not_open_this_one(): void
    {
        [, $challenge] = $this->waiting();
        $stranger = $this->createAccount('stranger@example.test');

        $this->api('POST', 'auth/google/recover', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'rec_auth' => $stranger['rec_auth']])->assertStatus(403);
    }

    public function test_the_24_words_after_the_request_ended_are_refused(): void
    {
        [$account, $challenge] = $this->waiting();
        $this->api('DELETE', 'auth/approvals/'.$challenge['challenge'], token: $account['token'])->assertOk();

        $this->api('POST', 'auth/google/recover', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'rec_auth' => $account['rec_auth']])->assertStatus(403);
    }

    public function test_disconnecting_google_meanwhile_ends_the_challenge_and_the_approval_and_releases_nothing(): void
    {
        $account = $this->createAccount('owner@gmail.com');
        $this->standInGoogle();
        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertOk();
        $challenge = $this->api('POST', 'auth/google', $this->googleBody())->json();
        $answered = $this->api('POST', 'auth/google', $this->googleBody())->json();
        $words = $this->sixWords();
        $this->answer($account, $answered, $words)->assertOk();

        $this->api('DELETE', 'account/google', ['current_auth_key' => $account['auth_key']], $account['token'])->assertOk();

        $this->assertSame(0, GoogleChallenge::query()->count());
        $this->poll($challenge, $words['appr_auth'])->assertStatus(403);
        $this->poll($answered, $words['appr_auth'])->assertStatus(403)->assertExactJson(['error' => 'invalid_challenge']);
        $this->api('POST', 'auth/google/recover', ['challenge' => $answered['challenge'], 'secret' => $answered['secret'], 'rec_auth' => $account['rec_auth']])->assertStatus(403);
    }

    public function test_a_challenge_whose_identity_is_no_longer_connected_releases_nothing_even_if_the_row_survived(): void
    {
        [$account, $challenge] = $this->waiting();
        $words = $this->sixWords();
        $this->answer($account, $challenge, $words)->assertOk();
        DB::table('accounts')->update(['google_sub' => 'someone-else']);

        $this->poll($challenge, $words['appr_auth'])->assertStatus(403)->assertExactJson(['error' => 'invalid_challenge']);
        $this->assertSame([], $this->api('GET', 'auth/approvals', token: $account['token'])->json('approvals'));
    }

    public function test_changing_the_password_ends_open_challenges_and_approvals_too(): void
    {
        $account = $this->createAccount('owner@gmail.com');
        $this->standInGoogle();
        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertOk();
        $challenge = $this->api('POST', 'auth/google', $this->googleBody())->json();
        $words = $this->sixWords();
        $this->answer($account, $challenge, $words)->assertOk();

        $this->api('PUT', 'account/password', [
            'current_auth_key' => $account['auth_key'], 'kdf' => ['m' => 262144, 't' => 3, 'p' => 4],
            'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73),
        ], $account['token'])->assertOk();

        $this->poll($challenge, $words['appr_auth'])->assertStatus(403)->assertExactJson(['error' => 'invalid_challenge']);
    }

    public function test_logging_out_the_other_macs_ends_open_approvals(): void
    {
        [$account, $challenge] = $this->waiting();
        $words = $this->sixWords();
        $this->answer($account, $challenge, $words)->assertOk();

        $this->api('POST', 'auth/logout-others', token: $account['token'])->assertOk();

        $this->poll($challenge, $words['appr_auth'])->assertStatus(403);
    }

    public function test_the_operator_ending_sessions_ends_open_approvals(): void
    {
        [$account, $challenge] = $this->waiting();
        $words = $this->sixWords();
        $this->answer($account, $challenge, $words)->assertOk();

        $this->assertSame(0, $this->artisan('account:end-sessions'));

        $this->poll($challenge, $words['appr_auth'])->assertStatus(403);
    }

    public function test_recovery_ends_open_approvals_too(): void
    {
        $account = $this->createAccount('owner@gmail.com');
        $this->standInGoogle();
        $this->api('PUT', 'account/google', $this->googleBody(['current_auth_key' => $account['auth_key']]), $account['token'])->assertOk();
        $challenge = $this->api('POST', 'auth/google', $this->googleBody())->json();
        $words = $this->sixWords();
        $this->answer($account, $challenge, $words)->assertOk();

        $recover = $this->api('POST', 'auth/recover', ['email' => 'owner@gmail.com', 'rec_auth' => $account['rec_auth']])->json('challenge');
        $grant = $this->api('POST', 'auth/recover/verify', ['challenge' => $recover, 'code' => $this->codeFor('owner@gmail.com')])->json('grant');
        $this->api('PUT', 'account/password', [
            'grant' => $grant, 'kdf' => ['m' => 262144, 't' => 3, 'p' => 4],
            'auth_key' => $this->bytes(), 'password_slot' => $this->bytes(73),
        ])->assertOk();

        $this->poll($challenge, $words['appr_auth'])->assertStatus(403);
    }

    public function test_the_proof_is_stored_as_a_keyed_hash(): void
    {
        [$account, $challenge] = $this->waiting();
        $words = $this->sixWords();
        $this->answer($account, $challenge, $words)->assertOk();

        $stored = (string) GoogleChallenge::query()->sole()->proof_hash;

        $this->assertNotSame($words['proof_hash'], $stored);
        $this->assertStringNotContainsString($words['appr_auth'], json_encode(DB::table('google_challenges')->get()));
    }

    public function test_the_wrapped_key_of_an_answer_rests_sealed_and_is_given_back_whole(): void
    {
        [$account, $challenge] = $this->waiting();
        $words = $this->sixWords();
        $ciphertext = $this->bytes(73);
        $this->api('PUT', 'auth/approvals/'.$challenge['challenge'], ['ciphertext' => $ciphertext, 'proof_hash' => $words['proof_hash']], $account['token'])->assertOk();

        $this->assertStringNotContainsString($ciphertext, json_encode(DB::table('google_challenges')->get()));
        $this->assertSame($ciphertext, $this->poll($challenge, $words['appr_auth'])->json('ciphertext'));
    }

    public function test_an_approval_does_not_accept_a_proof_that_is_not_32_bytes(): void
    {
        [$account, $challenge] = $this->waiting();

        $this->api('PUT', 'auth/approvals/'.$challenge['challenge'], ['ciphertext' => $this->bytes(73), 'proof_hash' => $this->bytes(16)], $account['token'])->assertStatus(422);
        $this->api('PUT', 'auth/approvals/'.$challenge['challenge'], ['ciphertext' => 'x', 'proof_hash' => $this->bytes()], $account['token'])->assertStatus(422);
    }

    /**
     * Starts a second session without going through Google, which is how a test gets a second signed-in Mac.
     *
     * @param  string  $accountId  The account
     * @return string The session's token
     */
    private function makeSession(string $accountId): string
    {
        return Account::query()->findOrFail($accountId)->startSession('Second Mac');
    }

    public function test_a_fresh_answer_clears_the_mismatch_of_the_one_before(): void
    {
        [$account, $challenge] = $this->waiting();
        $shown = $this->sixWords();
        $this->answer($account, $challenge, $this->sixWords())->assertOk();
        $this->poll($challenge, $shown['appr_auth'])->assertJsonPath('mismatch', true);
        $this->assertTrue(GoogleChallenge::query()->sole()->mismatch);

        $this->answer($account, $challenge, $shown)->assertOk();

        $this->assertFalse(GoogleChallenge::query()->sole()->mismatch);
    }

    public function test_a_challenge_for_an_identity_that_is_no_longer_the_one_connected_is_neither_listed_nor_answerable(): void
    {
        [$account, $challenge] = $this->waiting();
        $this->assertCount(1, $this->api('GET', 'auth/approvals', token: $account['token'])->json('approvals'));

        DB::table('accounts')->update(['google_sub' => 'another-identity']);

        $this->api('GET', 'auth/approvals', token: $account['token'])->assertJsonPath('approvals', []);
        $this->answer($account, $challenge, $this->sixWords())->assertStatus(404);
        $this->api('DELETE', 'auth/approvals/'.$challenge['challenge'], token: $account['token'])->assertStatus(404);
        $this->assertSame('waiting', GoogleChallenge::query()->sole()->state);
    }

    /**
     * Lists every member each approval endpoint that takes a body must be given.
     *
     * @return array<string, array{0: string, 1: string, 2: string}> The method, the path and the member left out
     */
    public static function requiredMembers(): array
    {
        $answer = 'auth/approvals/00000000-0000-4000-8000-000000000000';

        return [
            'answer without a ciphertext' => ['PUT', $answer, 'ciphertext'],
            'answer without a proof hash' => ['PUT', $answer, 'proof_hash'],
            'result without a challenge' => ['POST', 'auth/google/result', 'challenge'],
            'result without a secret' => ['POST', 'auth/google/result', 'secret'],
            'result without the proof' => ['POST', 'auth/google/result', 'appr_auth'],
            'recover without a challenge' => ['POST', 'auth/google/recover', 'challenge'],
            'recover without a secret' => ['POST', 'auth/google/recover', 'secret'],
            'recover without the words key' => ['POST', 'auth/google/recover', 'rec_auth'],
        ];
    }

    #[DataProvider('requiredMembers')]
    public function test_a_request_without_a_member_is_refused_with_422_and_never_a_server_error(string $method, string $uri, string $member): void
    {
        $account = $this->createAccount();
        $body = ['ciphertext' => $this->bytes(73), 'proof_hash' => $this->bytes(), 'challenge' => (string) Str::uuid(), 'secret' => $this->bytes(), 'appr_auth' => $this->bytes(), 'rec_auth' => $this->bytes()];
        $body = array_intersect_key($body, array_flip(match (true) {
            str_ends_with($uri, 'result') => ['challenge', 'secret', 'appr_auth'],
            str_ends_with($uri, 'recover') => ['challenge', 'secret', 'rec_auth'],
            default => ['ciphertext', 'proof_hash'],
        }));
        unset($body[$member]);

        $this->api($method, $uri, $body, $account['token'])->assertStatus(422)->assertExactJson(['error' => 'validation_failed']);
    }

    public function test_an_answer_takes_a_ciphertext_of_40_to_512_bytes_and_a_byte_less_or_more_is_refused(): void
    {
        $account = $this->createAccount();
        $address = 'auth/approvals/'.Str::uuid();

        // A well-formed answer to a challenge nobody made is a 404, which is how a body that passed is told from one that did not.
        foreach ([39 => 422, 40 => 404, 512 => 404, 513 => 422] as $bytes => $status) {
            $this->api('PUT', $address, ['ciphertext' => $this->bytes($bytes), 'proof_hash' => $this->bytes()], $account['token'])->assertStatus($status);
        }
    }

    public function test_the_address_of_an_approval_may_be_written_in_capitals(): void
    {
        [$account, $challenge] = $this->waiting();
        $words = $this->sixWords();

        $this->api('PUT', 'auth/approvals/'.strtoupper($challenge['challenge']), ['ciphertext' => $this->bytes(73), 'proof_hash' => $words['proof_hash']], $account['token'])->assertOk()->assertExactJson(['state' => 'answered']);
        $this->api('DELETE', 'auth/approvals/'.strtoupper($challenge['challenge']), token: $account['token'])->assertStatus(409)->assertExactJson(['error' => 'already_answered']);
        $this->api('POST', 'auth/google/result', ['challenge' => strtoupper($challenge['challenge']), 'secret' => $challenge['secret'], 'appr_auth' => $words['appr_auth']])->assertOk()->assertJsonPath('state', 'approved');
    }

    public function test_an_approval_address_that_is_not_a_uuid_is_not_found(): void
    {
        $account = $this->createAccount();

        $this->api('PUT', 'auth/approvals/not-a-uuid', ['ciphertext' => $this->bytes(73), 'proof_hash' => $this->bytes()], $account['token'])->assertStatus(404)->assertExactJson(['error' => 'not_found']);
        $this->api('DELETE', 'auth/approvals/not-a-uuid', token: $account['token'])->assertStatus(404)->assertExactJson(['error' => 'not_found']);
    }

    public function test_the_24_words_may_be_sent_with_the_challenge_in_capitals(): void
    {
        [$account, $challenge] = $this->waiting();

        $this->api('POST', 'auth/google/recover', ['challenge' => strtoupper($challenge['challenge']), 'secret' => $challenge['secret'], 'rec_auth' => $account['rec_auth']])->assertOk();
    }

    public function test_the_tries_a_challenge_has_used_are_kept_and_the_ones_left_never_go_below_zero(): void
    {
        [$account, $challenge] = $this->waiting();
        $shown = $this->sixWords();

        foreach (range(1, 5) as $ignored) {
            $this->answer($account, $challenge, $this->sixWords())->assertOk();
            $this->poll($challenge, $shown['appr_auth'])->assertOk();
        }

        $this->assertSame(5, GoogleChallenge::query()->sole()->tries);

        // A challenge that is still waiting with more tries spent than the limit allows says none are left, not a negative number.
        GoogleChallenge::query()->update(['state' => 'waiting', 'ended_reason' => null, 'tries' => 7]);
        $this->poll($challenge, $shown['appr_auth'])->assertExactJson(['state' => 'waiting', 'mismatch' => true, 'tries_left' => 0]);
        $this->assertSame(0, $this->api('GET', 'auth/approvals', token: $account['token'])->json('approvals.0.tries_left'));

        GoogleChallenge::query()->update(['tries' => 5]);
        $this->assertSame(0, $this->api('GET', 'auth/approvals', token: $account['token'])->json('approvals.0.tries_left'));
    }

    public function test_the_tries_of_the_24_words_are_kept_too(): void
    {
        [, $challenge] = $this->waiting();

        foreach (range(1, 5) as $ignored) {
            $this->api('POST', 'auth/google/recover', ['challenge' => $challenge['challenge'], 'secret' => $challenge['secret'], 'rec_auth' => $this->bytes()])->assertStatus(403);
        }

        $this->assertSame(5, GoogleChallenge::query()->sole()->tries);
    }

    public function test_a_challenge_stays_for_an_hour_after_it_ended_and_is_swept_when_the_next_is_made(): void
    {
        [, $first] = $this->waiting();

        // The first challenge ended ten minutes in; 59 minutes later it is still there to tell the new Mac why.
        $this->travel(69)->minutes();
        $this->standInGoogle();
        $this->api('POST', 'auth/google', $this->googleBody())->assertOk();
        $this->assertTrue(GoogleChallenge::query()->whereKey($first['challenge'])->exists());

        $this->travel(2)->minutes();
        $this->standInGoogle();
        $this->api('POST', 'auth/google', $this->googleBody())->assertOk();
        $this->assertFalse(GoogleChallenge::query()->whereKey($first['challenge'])->exists());
    }

    public function test_an_account_opens_five_challenges_in_ten_minutes_whatever_becomes_of_them(): void
    {
        [$account] = $this->waiting();
        $this->standInGoogle();
        $this->freezeTime();
        $open = fn () => $this->api('POST', 'auth/google', $this->googleBody());

        foreach (range(1, 4) as $ignored) {
            $challenge = $open()->assertOk()->json('challenge');
            $this->api('DELETE', "auth/approvals/$challenge", token: $account['token'])->assertOk();
            $this->travel(10)->seconds();
        }

        $refused = $open()->assertStatus(429)->assertExactJson(['error' => 'too_many_attempts']);
        $this->assertSame((string) (600 - 40), $refused->headers->get('Retry-After'));
        $this->assertSame(5, GoogleChallenge::query()->count());

        // The time of the first two, opened together, is up.
        $this->travel(561)->seconds();
        $open()->assertOk();
        $open()->assertOk();
        $open()->assertStatus(429);
    }

    public function test_the_challenges_of_one_account_take_nothing_from_another(): void
    {
        $this->createGoogleAccount('mine@gmail.com', 'mine');
        $this->createGoogleAccount('yours@gmail.com', 'yours');
        $this->standInGoogle(['sub' => 'mine', 'email' => 'mine@gmail.com']);
        foreach (range(1, 5) as $ignored) {
            $this->api('POST', 'auth/google', $this->googleBody())->assertOk();
        }

        $this->standInGoogle(['sub' => 'yours', 'email' => 'yours@gmail.com']);
        $this->api('POST', 'auth/google', $this->googleBody())->assertOk()->assertJsonPath('status', 'challenge');
    }

    public function test_the_time_to_wait_for_another_challenge_is_rounded_up(): void
    {
        $this->waiting();
        $this->standInGoogle();
        config(['rckeep.approval.open' => 1]);

        $this->travelTo(GoogleChallenge::query()->sole()->expires_at->subMilliseconds(400));

        $this->api('POST', 'auth/google', $this->googleBody())->assertStatus(429)->assertHeader('Retry-After', '1');
    }
}
