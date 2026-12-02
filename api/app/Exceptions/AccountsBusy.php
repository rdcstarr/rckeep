<?php

namespace App\Exceptions;

use RuntimeException;

/**
 * The accounts could not be locked in time by a console command, so nothing was done.
 */
class AccountsBusy extends RuntimeException {}
