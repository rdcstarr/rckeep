<?php

use App\Http\Controllers\ApprovalController;
use App\Http\Controllers\ChallengeController;
use App\Http\Controllers\GitHubConnectionController;
use App\Http\Controllers\GitHubController;
use App\Http\Controllers\GoogleConnectionController;
use App\Http\Controllers\GoogleController;
use App\Http\Controllers\HealthController;
use App\Http\Controllers\LoginController;
use App\Http\Controllers\ParamsController;
use App\Http\Controllers\PasswordController;
use App\Http\Controllers\RecoveryController;
use App\Http\Controllers\RegistrationController;
use App\Http\Controllers\SessionController;
use App\Http\Controllers\VaultController;
use Illuminate\Support\Facades\Route;

// Mounted under /v1 by bootstrap/app.php.

Route::get('health', HealthController::class);

Route::prefix('auth')->group(function (): void {
    Route::post('params', ParamsController::class);

    Route::post('register/start', [RegistrationController::class, 'start']);
    Route::post('register/verify', [RegistrationController::class, 'verify']);
    Route::post('register', [RegistrationController::class, 'store']);

    Route::post('login', [LoginController::class, 'login']);
    Route::post('login/verify', [LoginController::class, 'verify']);

    Route::post('recover', [RecoveryController::class, 'start']);
    Route::post('recover/verify', [RecoveryController::class, 'verify']);

    Route::get('google', [GoogleController::class, 'show']);
    Route::post('google', [GoogleController::class, 'store']);
    Route::post('google/result', [ChallengeController::class, 'result']);
    Route::post('google/recover', [ChallengeController::class, 'recover']);

    Route::get('github', [GitHubController::class, 'show']);
    Route::post('github', [GitHubController::class, 'store']);
    Route::post('github/result', [ChallengeController::class, 'result']);
    Route::post('github/recover', [ChallengeController::class, 'recover']);

    Route::middleware(['bearer', 'auth:sanctum'])->group(function (): void {
        Route::post('logout', [SessionController::class, 'logout']);
        Route::post('logout-others', [SessionController::class, 'others']);

        Route::get('approvals', [ApprovalController::class, 'index']);
        Route::put('approvals/{id}', [ApprovalController::class, 'update']);
        Route::delete('approvals/{id}', [ApprovalController::class, 'destroy']);
    });
});

// Takes a recovery grant or a session itself, so the controller decides which.
Route::put('account/password', [PasswordController::class, 'update'])->middleware('bearer');

Route::middleware(['bearer', 'auth:sanctum'])->group(function (): void {
    Route::put('account/google', [GoogleConnectionController::class, 'connect']);
    Route::delete('account/google', [GoogleConnectionController::class, 'disconnect']);
    Route::put('account/github', [GitHubConnectionController::class, 'connect']);
    Route::delete('account/github', [GitHubConnectionController::class, 'disconnect']);

    Route::get('vault', [VaultController::class, 'index']);
    Route::put('vault/items/{uuid}', [VaultController::class, 'put']);
});
