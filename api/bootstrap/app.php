<?php

use App\Exceptions\ApiException;
use App\Exceptions\ErrorBodies;
use App\Http\Middleware\RejectMalformedBearer;
use App\Http\Middleware\RequireCurrentClient;
use App\Http\Middleware\RequireJson;
use Illuminate\Contracts\Auth\Middleware\AuthenticatesRequests;
use Illuminate\Database\QueryException;
use Illuminate\Foundation\Application;
use Illuminate\Foundation\Configuration\Exceptions;
use Illuminate\Foundation\Configuration\Middleware;
use Illuminate\Support\Facades\Log;

// A trace that carries its arguments would put a request's secrets into the log; the default is Off outside production.
ini_set('zend.exception_ignore_args', '1');

return Application::configure(basePath: dirname(__DIR__))
    ->withRouting(
        api: __DIR__.'/../routes/api.php',
        commands: __DIR__.'/../routes/console.php',
        apiPrefix: 'v1',
    )
    ->withMiddleware(function (Middleware $middleware): void {
        $middleware->prepend([RequireCurrentClient::class, RequireJson::class]);
        // A token that cannot be ours is refused before the guard looks it up, but only where a token is read at all.
        $middleware->prependToPriorityList(before: AuthenticatesRequests::class, prepend: RejectMalformedBearer::class);
        $middleware->alias(['bearer' => RejectMalformedBearer::class]);
        // There is no login page: a request that is not signed in is answered with 401, whatever it accepts.
        $middleware->redirectGuestsTo(fn () => null);
    })
    ->withExceptions(function (Exceptions $exceptions): void {
        $exceptions->shouldRenderJsonWhen(fn () => true);
        $exceptions->dontReport(ApiException::class);
        // PostgreSQL's own message quotes the values of a failed statement, so only its state and the statement go to the log.
        $exceptions->report(function (QueryException $e): void {
            Log::error('Database error: SQLSTATE['.$e->getCode().'] '.$e->getSql());
        })->stop();
        $exceptions->render(new ErrorBodies);
    })->create();
