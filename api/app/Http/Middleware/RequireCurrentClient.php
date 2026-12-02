<?php

namespace App\Http\Middleware;

use App\Exceptions\ApiException;
use Closure;
use Illuminate\Http\Request;
use Symfony\Component\HttpFoundation\Response;

/**
 * Turns away clients older than the minimum, and clients that do not say what they are, with 426.
 */
class RequireCurrentClient
{
    /**
     * Checks the `Rckeep/<semver>` product in the User-Agent; `health` answers every client.
     *
     * @param  Request  $request  The incoming request
     * @param  Closure  $next  The rest of the stack
     * @return Response The next answer, or 426
     */
    public function handle(Request $request, Closure $next): Response
    {
        if ($request->is('v1/health')) {
            return $next($request);
        }

        $found = preg_match('~(?:^|\s)Rckeep/(\d+\.\d+\.\d+)(?:[-+][0-9A-Za-z.+-]*)?(?:\s|$)~', (string) $request->userAgent(), $match);

        if ($found !== 1 || version_compare($match[1], (string) config('rckeep.min_client_version'), '<')) {
            throw new ApiException(426, 'upgrade_required');
        }

        return $next($request);
    }
}
