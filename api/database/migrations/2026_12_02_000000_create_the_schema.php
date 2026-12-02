<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    /**
     * Creates every table the service keeps, in the shape the code reads.
     */
    public function up(): void
    {
        if (Schema::hasTable('accounts')) {
            throw new RuntimeException('This database already holds the tables of an earlier version, which this version cannot open or upgrade: start from an empty database, or stay on the previous version. Nothing was changed.');
        }

        Schema::create('cache', function (Blueprint $table) {
            $table->string('key')->primary();
            $table->mediumText('value');
            $table->bigInteger('expiration')->index();
        });

        Schema::create('cache_locks', function (Blueprint $table) {
            $table->string('key')->primary();
            $table->string('owner');
            $table->bigInteger('expiration')->index();
        });

        // Serves the prefix searches the rate limits make on the key.
        DB::statement('CREATE INDEX cache_key_prefix ON cache (key text_pattern_ops)');

        Schema::create('accounts', function (Blueprint $table) {
            // Made on the Mac; it is part of every item's authenticated data.
            $table->uuid('id')->primary();
            $table->string('email')->unique();
            $table->unsignedInteger('kdf_m')->nullable();
            $table->unsignedSmallInteger('kdf_t')->nullable();
            $table->unsignedSmallInteger('kdf_p')->nullable();
            $table->string('password_verifier')->nullable();
            $table->text('password_slot')->nullable();
            $table->string('recovery_verifier');
            $table->text('recovery_slot');
            $table->string('google_sub')->nullable()->unique();
            $table->timestamps();
            // Made by the server: the account's hashes and slots are bound to it, so a row deleted and made again does not inherit them.
            $table->string('nonce')->default('');
        });

        // The password's pieces come together or not at all, and an account opens some way without one only through Google.
        DB::statement('ALTER TABLE accounts ADD CONSTRAINT accounts_password_together CHECK (
            (password_verifier IS NULL) = (password_slot IS NULL)
            AND (password_verifier IS NULL) = (kdf_m IS NULL)
            AND (password_verifier IS NOT NULL OR google_sub IS NOT NULL)
        )');

        Schema::create('personal_access_tokens', function (Blueprint $table) {
            $table->id();
            $table->uuidMorphs('tokenable');
            $table->text('name');
            $table->string('token', 64)->unique();
            $table->text('abilities')->nullable();
            $table->timestamp('last_used_at')->nullable();
            $table->timestamp('expires_at')->nullable()->index();
            $table->timestamps();
            // A keyed hash over what the session holds: a row changed or written by hand has none that matches.
            $table->string('seal')->default('');
        });

        Schema::create('codes', function (Blueprint $table) {
            $table->id();
            $table->string('purpose');
            $table->string('email');
            $table->foreignUuid('account_id')->nullable()->constrained()->cascadeOnDelete();
            // The handle a challenge or a pending registration is known by, as a hash; null for a plain registration.
            $table->string('handle_hash')->nullable()->unique();
            $table->string('google_sub')->nullable();
            $table->string('code_hash');
            $table->unsignedSmallInteger('attempts')->default(0);
            $table->timestamp('expires_at');
            $table->timestamp('used_at')->nullable();
            $table->timestamp('created_at');

            $table->index(['email', 'purpose']);
            $table->index('expires_at', 'codes_expires_at');
        });

        Schema::create('grants', function (Blueprint $table) {
            $table->id();
            $table->string('kind');
            $table->string('secret_hash')->unique();
            // What a registration grant holds server-side, so the Mac never names them.
            $table->string('email')->nullable();
            $table->string('google_sub')->nullable();
            // Whose reset it is; for a used registration grant, the account it created.
            $table->foreignUuid('account_id')->nullable()->constrained()->cascadeOnDelete();
            $table->timestamp('expires_at');
            $table->timestamp('used_at')->nullable();
            $table->timestamp('created_at');
            // A keyed hash over the grant's secret, kind, account, address, identity and expiry: a row changed or written by hand has none that matches.
            $table->string('seal')->default('');
        });

        Schema::create('google_challenges', function (Blueprint $table) {
            $table->uuid('id')->primary();
            $table->string('secret_hash');
            $table->foreignUuid('account_id')->constrained()->cascadeOnDelete();
            $table->string('google_sub');
            $table->string('mac_name');
            // waiting, answered or ended; an ended one says why in `ended_reason`.
            $table->string('state');
            $table->string('ended_reason')->nullable();
            $table->text('ciphertext')->nullable();
            $table->string('proof_hash')->nullable();
            $table->boolean('mismatch')->default(false);
            $table->unsignedSmallInteger('tries')->default(0);
            $table->timestamp('expires_at');
            $table->timestamp('created_at');
            // Which session answered, so each Mac is told whether the answer is its own.
            $table->unsignedBigInteger('answered_by')->nullable();
            // A keyed hash over what the challenge holds: a row changed or written by hand has none that matches.
            $table->string('seal')->default('');
        });

        Schema::create('vault_items', function (Blueprint $table) {
            $table->foreignUuid('account_id')->constrained()->cascadeOnDelete();
            $table->uuid('id');
            $table->string('kind');
            $table->unsignedBigInteger('revision');
            // The one thing about an item the server is told: a removal is an encrypted tombstone, flagged here.
            $table->boolean('deleted')->default(false);
            $table->text('ciphertext');
            $table->timestamps();

            $table->primary(['account_id', 'id']);
        });

        // One live storage per account, enforced where a race cannot get past it, and one `phrase`.
        DB::statement("CREATE UNIQUE INDEX vault_items_one_live_storage ON vault_items (account_id) WHERE kind = 'storage' AND NOT deleted");
        DB::statement("CREATE UNIQUE INDEX vault_items_one_phrase ON vault_items (account_id) WHERE kind = 'phrase'");
        DB::statement("ALTER TABLE vault_items ADD CONSTRAINT vault_items_kind CHECK (kind IN ('storage', 'phrase') AND revision >= 1)");
    }

    /**
     * Drops what `up` created.
     */
    public function down(): void
    {
        Schema::dropIfExists('vault_items');
        Schema::dropIfExists('google_challenges');
        Schema::dropIfExists('grants');
        Schema::dropIfExists('codes');
        Schema::dropIfExists('personal_access_tokens');
        Schema::dropIfExists('accounts');
        Schema::dropIfExists('cache_locks');
        Schema::dropIfExists('cache');
    }
};
