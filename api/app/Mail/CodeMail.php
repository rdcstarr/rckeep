<?php

namespace App\Mail;

use App\Support\Origin;
use Illuminate\Mail\Mailable;
use Illuminate\Mail\Mailables\Content;
use Illuminate\Mail\Mailables\Envelope;

/**
 * The mail that carries a code, as HTML and as plain text that says the same, worded through the translator.
 */
class CodeMail extends Mailable
{
    /**
     * Builds the mail.
     *
     * @param  string  $purpose  Why the code was asked for: register, login or recover
     * @param  string  $code  The eight digits
     * @param  int  $minutes  How long the code works
     */
    public function __construct(
        public readonly string $purpose,
        public readonly string $code,
        public readonly int $minutes,
    ) {}

    /**
     * Words the subject; who sends it and who gets the replies is the mailer's configuration.
     *
     * @return Envelope What the mail says on the outside
     */
    public function envelope(): Envelope
    {
        return new Envelope(subject: __('mail.code.subject', ['server' => Origin::name()]));
    }

    /**
     * Names the two parts and words what both of them say.
     *
     * @return Content The HTML part and the plain-text one, with their sentences
     */
    public function content(): Content
    {
        return new Content(
            view: 'mail.code',
            text: 'mail.code-text',
            with: [
                'use' => __('mail.code.use', ['purpose' => __("mail.code.purpose.{$this->purpose}")]),
                'only' => __('mail.code.only', ['server' => Origin::name()]),
                'server' => Origin::name(),
                'works' => __('mail.code.works', ['minutes' => $this->minutes]),
                'unasked' => __("mail.code.unasked.{$this->purpose}"),
            ],
        );
    }
}
