<?php

namespace App\Http\Controllers;

use App\Support\Origin;
use Illuminate\Http\JsonResponse;

/**
 * Tells a client which protocol this server speaks, at which address it is and which commit is deployed, whatever the client's version.
 */
class HealthController
{
    /**
     * Answers the health request.
     *
     * @return JsonResponse The protocol number, the server's own address, and the deployed commit or null when none was written
     */
    public function __invoke(): JsonResponse
    {
        $commit = is_file($file = (string) config('rckeep.commit_file')) ? trim((string) file_get_contents($file)) : '';

        return response()->json([
            'protocol' => (int) config('rckeep.protocol'),
            // What proofs, nonces and mails name: an app that reached the server elsewhere has to be told.
            'server' => Origin::current(),
            'commit' => preg_match('/^[0-9a-f]{7,64}$/', $commit) === 1 ? $commit : null,
        ]);
    }
}
