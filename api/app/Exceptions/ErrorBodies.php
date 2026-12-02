<?php

namespace App\Exceptions;

use Illuminate\Auth\AuthenticationException;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Validation\ValidationException;
use Symfony\Component\HttpKernel\Exception\HttpExceptionInterface;
use Throwable;

/**
 * Turns every exception into `{"error": "<stable_code>"}`, so nothing about an exception ever reaches a client.
 */
final class ErrorBodies
{
    /**
     * Renders an exception for a client.
     *
     * @param  Throwable  $e  What was thrown
     * @param  Request  $request  The request that caused it
     * @return JsonResponse The error body with its status and headers
     */
    public function __invoke(Throwable $e, Request $request): JsonResponse
    {
        if ($e instanceof ApiException) {
            return response()->json(['error' => $e->error] + $e->extra, $e->status, $e->headers);
        }

        // Laravel has already turned a missing model into a 404 HTTP exception by the time a renderer sees it.
        [$status, $error] = match (true) {
            $e instanceof AuthenticationException => [401, 'unauthenticated'],
            $e instanceof ValidationException => [422, 'validation_failed'],
            $e instanceof HttpExceptionInterface => [$e->getStatusCode(), match ($e->getStatusCode()) {
                404 => 'not_found',
                405 => 'method_not_allowed',
                413 => 'payload_too_large',
                415 => 'unsupported_media_type',
                default => 'http_error',
            }],
            default => [500, 'server_error'],
        };

        return response()->json(['error' => $error], $status, $e instanceof HttpExceptionInterface ? $e->getHeaders() : []);
    }
}
