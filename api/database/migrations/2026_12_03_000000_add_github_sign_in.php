<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    /**
     * Adds the GitHub identity beside Google's, and nothing else: every column and check the earlier version reads stays as it was.
     */
    public function up(): void
    {
        Schema::table('accounts', function (Blueprint $table) {
            $table->string('github_id')->nullable()->unique();
        });

        Schema::table('codes', function (Blueprint $table) {
            $table->string('github_id')->nullable();
        });

        Schema::table('grants', function (Blueprint $table) {
            $table->string('github_id')->nullable();
        });

        // The table keeps its name: the earlier version's image reads it after a rollback.
        Schema::table('google_challenges', function (Blueprint $table) {
            $table->string('github_id')->nullable();
        });

        DB::statement('ALTER TABLE google_challenges ALTER COLUMN google_sub DROP NOT NULL');
        DB::statement('ALTER TABLE google_challenges ADD CONSTRAINT google_challenges_one_identity CHECK ((google_sub IS NULL) <> (github_id IS NULL))');

        $this->replaceWayInCheck('password_verifier IS NOT NULL OR google_sub IS NOT NULL OR github_id IS NOT NULL');
    }

    /**
     * Takes the GitHub identity away again; it refuses while an account has no other way in, which the earlier check would reject.
     */
    public function down(): void
    {
        if (DB::table('accounts')->whereNull('password_verifier')->whereNull('google_sub')->exists()) {
            throw new RuntimeException('An account can only be opened with GitHub: give it a password or Google first. Nothing was changed.');
        }

        $this->replaceWayInCheck('password_verifier IS NOT NULL OR google_sub IS NOT NULL');

        // A GitHub challenge is a few minutes of waiting, and the column it lives in cannot hold it once Google's is required again.
        DB::table('google_challenges')->whereNull('google_sub')->delete();
        DB::statement('ALTER TABLE google_challenges DROP CONSTRAINT google_challenges_one_identity');
        DB::statement('ALTER TABLE google_challenges ALTER COLUMN google_sub SET NOT NULL');

        Schema::table('google_challenges', function (Blueprint $table) {
            $table->dropColumn('github_id');
        });

        Schema::table('grants', function (Blueprint $table) {
            $table->dropColumn('github_id');
        });

        Schema::table('codes', function (Blueprint $table) {
            $table->dropColumn('github_id');
        });

        Schema::table('accounts', function (Blueprint $table) {
            $table->dropColumn('github_id');
        });
    }

    /**
     * Replaces the check that an account's password pieces come together and that it opens some way.
     *
     * @param  string  $ways  The condition that says an account has a way in
     */
    private function replaceWayInCheck(string $ways): void
    {
        DB::statement('ALTER TABLE accounts DROP CONSTRAINT accounts_password_together');
        DB::statement("ALTER TABLE accounts ADD CONSTRAINT accounts_password_together CHECK (
            (password_verifier IS NULL) = (password_slot IS NULL)
            AND (password_verifier IS NULL) = (kdf_m IS NULL)
            AND ($ways)
        )");
    }
};
