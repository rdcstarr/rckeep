<?php

namespace App\Http\Controllers;

use App\Exceptions\ApiException;
use App\Http\Requests\ApprovalAnswerRequest;
use App\Models\Account;
use App\Services\Approvals;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Str;

/**
 * What a signed-in Mac does for a new one: sees that it waits, answers it with the wrapped key, or denies it.
 */
class ApprovalController
{
    /**
     * Wires the approvals.
     *
     * @param  Approvals  $approvals  The challenges' life
     */
    public function __construct(private readonly Approvals $approvals) {}

    /**
     * Lists the new Macs waiting for an answer.
     *
     * @param  Request  $request  An authenticated request
     * @return JsonResponse The waiting approvals
     */
    public function index(Request $request): JsonResponse
    {
        /** @var Account $account */
        $account = $request->user();

        return response()->json(['approvals' => $this->approvals->waiting($account)]);
    }

    /**
     * Answers a new Mac with the account key wrapped under its six words.
     *
     * @param  ApprovalAnswerRequest  $request  The ciphertext and the proof hash
     * @param  string  $id  The approval's id
     * @return JsonResponse The new state
     */
    public function update(ApprovalAnswerRequest $request, string $id): JsonResponse
    {
        /** @var Account $account */
        $account = $request->user();
        $this->approvals->answer($account, $this->idOf($id), $request->input('ciphertext'), $request->input('proof_hash'));

        return response()->json(['state' => 'answered']);
    }

    /**
     * Denies a new Mac.
     *
     * @param  Request  $request  An authenticated request
     * @param  string  $id  The approval's id
     * @return JsonResponse The new state
     */
    public function destroy(Request $request, string $id): JsonResponse
    {
        /** @var Account $account */
        $account = $request->user();
        $this->approvals->deny($account, $this->idOf($id));

        return response()->json(['state' => 'denied']);
    }

    /**
     * Reads the id from the path in its one spelling.
     *
     * @param  string  $id  What the path held
     * @return string The id in lower case
     */
    private function idOf(string $id): string
    {
        return Str::isUuid($id) ? strtolower($id) : throw new ApiException(404, 'not_found');
    }
}
