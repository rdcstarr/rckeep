<?php

use App\Support\BodyLimit;
use Illuminate\Foundation\Application;
use Illuminate\Http\Request;

define('LARAVEL_START', microtime(true));

// Determine if the application is in maintenance mode...
if (file_exists($maintenance = __DIR__.'/../storage/framework/maintenance.php')) {
    require $maintenance;
}

// Register the Composer autoloader...
require __DIR__.'/../vendor/autoload.php';

// Laravel parses a JSON body while it captures the request, before any middleware could refuse it.
if (BodyLimit::exceeded((string) file_get_contents('php://input', length: BodyLimit::BYTES + 1))) {
    http_response_code(413);
    header('Content-Type: application/json');
    exit('{"error":"payload_too_large"}');
}

// Bootstrap Laravel and handle the request...
/** @var Application $app */
$app = require_once __DIR__.'/../bootstrap/app.php';

$app->handleRequest(Request::capture());
