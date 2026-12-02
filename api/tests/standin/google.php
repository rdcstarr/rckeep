<?php

// A stand-in for Google's token endpoint, started by compose.test.yaml (`php -S 0.0.0.0:9000 google.php`).
//
// The authorization code is what makes an answer: `standin.` followed by the base64url of a JSON object. Its members
// become claims of the ID token over the defaults of a valid Google answer, so a test chooses the subject, the address,
// the nonce, `hd` and so on. `code_challenge` and `redirect_uri` are not claims: when present, the exchange must
// bring the verifier of that S256 challenge and that redirect, as Google would. Any other code is refused as an
// invalid grant.

/**
 * Sends a JSON answer.
 *
 * @param  array<string, mixed>  $body  What to say
 * @param  int  $status  The HTTP status
 */
function answer(array $body, int $status = 200): void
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

$path = parse_url($_SERVER['REQUEST_URI'], PHP_URL_PATH);

if ($path === '/health') {
    echo 'ok';

    return;
}

if ($path !== '/token' || $_SERVER['REQUEST_METHOD'] !== 'POST') {
    answer(['error' => 'not_found'], 404);

    return;
}

$code = (string) ($_POST['code'] ?? '');
$claims = str_starts_with($code, 'standin.')
    ? json_decode((string) base64_decode(strtr(substr($code, 8), '-_', '+/')), true)
    : null;

if (! is_array($claims)) {
    answer(['error' => 'invalid_grant', 'error_description' => 'Malformed auth code.'], 400);

    return;
}

$challenge = $claims['code_challenge'] ?? null;
$redirect = $claims['redirect_uri'] ?? null;
unset($claims['code_challenge'], $claims['redirect_uri']);

if (($challenge !== null && ! hash_equals($challenge, b64(hash('sha256', (string) ($_POST['code_verifier'] ?? ''), true))))
    || ($redirect !== null && $redirect !== ($_POST['redirect_uri'] ?? null))) {
    answer(['error' => 'invalid_grant', 'error_description' => 'Bad Request'], 400);

    return;
}

$claims += [
    'iss' => 'https://accounts.google.com',
    'aud' => (string) ($_POST['client_id'] ?? ''),
    'iat' => time(),
    'exp' => time() + 3600,
    'sub' => 'standin-subject',
    'email' => 'owner@gmail.com',
    'email_verified' => true,
];

answer([
    'access_token' => 'standin-access-token',
    'expires_in' => 3599,
    'scope' => 'openid https://www.googleapis.com/auth/userinfo.email',
    'token_type' => 'Bearer',
    'id_token' => b64('{"alg":"RS256","typ":"JWT"}').'.'.b64((string) json_encode($claims)).'.'.b64('standin-signature'),
]);
