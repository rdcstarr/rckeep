<?php

namespace App\Http\Middleware;

use App\Exceptions\ApiException;
use Closure;
use Illuminate\Http\Request;
use Symfony\Component\HttpFoundation\Response;

/**
 * Takes JSON and nothing else: a body in any other form is refused, so no secret travels as a form field.
 */
class RequireJson
{
    /**
     * Refuses a request that carries a body that is not JSON.
     *
     * @param  Request  $request  The incoming request
     * @param  Closure  $next  The rest of the stack
     * @return Response The next answer, or 415
     */
    public function handle(Request $request, Closure $next): Response
    {
        // A multipart body is read by PHP before the application sees it, so `getContent()` is empty and the fields are in these two bags.
        if (($request->getContent() !== '' || $request->request->count() > 0 || $request->files->count() > 0) && ! $request->isJson()) {
            throw new ApiException(415, 'unsupported_media_type');
        }

        return $next($request);
    }
}
