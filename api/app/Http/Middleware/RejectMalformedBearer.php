<?php

namespace App\Http\Middleware;

use App\Exceptions\ApiException;
use Closure;
use Illuminate\Http\Request;
use Symfony\Component\HttpFoundation\Response;

/**
 * Answers 401 to a bearer token that cannot be one of ours, before the database is asked about an id that does not fit it.
 */
class RejectMalformedBearer
{
    /**
     * Checks the shape of the bearer token, if there is one.
     *
     * @param  Request  $request  The incoming request
     * @param  Closure  $next  The rest of the stack
     * @return Response The next answer, or 401
     */
    public function handle(Request $request, Closure $next): Response
    {
        $header = $request->header('Authorization');

        if ($header !== null && preg_match('/^Bearer \d{1,18}\|[A-Za-z0-9]{20,100}$/', $header) !== 1) {
            throw new ApiException(401, 'unauthenticated');
        }

        return $next($request);
    }
}
