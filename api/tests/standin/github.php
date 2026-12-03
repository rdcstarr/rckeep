<?php

// A stand-in for GitHub's token endpoint and API, started by compose.test.yaml (`php -S 0.0.0.0:9000 github.php`).
//
// The authorization code is what makes an answer: `standin.` followed by the base64url of a JSON object with `id` and
// `emails` (a list of GitHub's own entries), the identity the code is for, and `code_challenge`, the S256 challenge the
// Mac asked with. As GitHub does, the token endpoint answers a code it does not accept, or whose verifier does not make
// that challenge, with HTTP 200 and an `error` member, never with an error status.
//
// The access token carries the identity, because `php -S` keeps nothing between requests: `standin.` and the same JSON.
// The user and emails endpoints read it back; the revocation endpoint answers 204 to any client that sends its basic auth.

/**
 * Sends a JSON answer.
 *
 * @param  mixed  $body  What to say
 * @param  int  $status  The HTTP status
 */
function answer(mixed $body, int $status = 200): void
{
    http_response_code($status);
    header('Content-Type: application/json');
    echo json_encode($body);
}

/**
 * Writes bytes as unpadded base64url.
 *
 * @param  string  $raw  The bytes
 * @return string The text
 */
function b64(string $raw): string
{
    return rtrim(strtr(base64_encode($raw), '+/', '-_'), '=');
}

/**
 * Reads what `standin.<base64url JSON>` holds.
 *
 * @param  string  $value  A code or an access token
 * @return array<string, mixed>|null The members, or null when it is not one of ours
 */
function unpack_standin(string $value): ?array
{
    $json = str_starts_with($value, 'standin.') ? json_decode((string) base64_decode(strtr(substr($value, 8), '-_', '+/')), true) : null;

    return is_array($json) ? $json : null;
}

$path = parse_url($_SERVER['REQUEST_URI'], PHP_URL_PATH);
$method = $_SERVER['REQUEST_METHOD'];

if ($path === '/health') {
    echo 'ok';

    return;
}

if ($path === '/login/oauth/access_token' && $method === 'POST') {
    $identity = unpack_standin((string) ($_POST['code'] ?? ''));

    if ($identity === null) {
        answer(['error' => 'bad_verification_code', 'error_description' => 'The code passed is incorrect or expired.']);

        return;
    }

    $challenge = $identity['code_challenge'] ?? null;
    unset($identity['code_challenge']);

    if ($challenge !== null && ! hash_equals($challenge, b64(hash('sha256', (string) ($_POST['code_verifier'] ?? ''), true)))) {
        answer(['error' => 'bad_verification_code', 'error_description' => 'The code passed is incorrect or expired.']);

        return;
    }

    answer(['access_token' => 'standin.'.b64((string) json_encode($identity)), 'token_type' => 'bearer', 'scope' => 'user:email']);

    return;
}

if (in_array($path, ['/user', '/user/emails'], true) && $method === 'GET') {
    $bearer = (string) preg_replace('/^Bearer /', '', $_SERVER['HTTP_AUTHORIZATION'] ?? '');
    $identity = unpack_standin($bearer);

    if ($identity === null || ($_SERVER['HTTP_USER_AGENT'] ?? '') === '') {
        answer(['message' => 'Bad credentials'], 401);

        return;
    }

    $path === '/user' ? answer(['id' => $identity['id'] ?? 1, 'login' => 'standin']) : answer($identity['emails'] ?? []);

    return;
}

if (preg_match('~^/applications/[^/]+/token$~', (string) $path) === 1 && $method === 'DELETE') {
    isset($_SERVER['PHP_AUTH_USER']) ? http_response_code(204) : answer(['message' => 'Requires authentication'], 401);

    return;
}

answer(['message' => 'Not Found'], 404);
