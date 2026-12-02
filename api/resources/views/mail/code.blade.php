{{-- Tables and inline styles, because mail apps drop the rest; the style block holds only what dark needs. Nothing else is eight digits long, so the code is the only such run. --}}
<!DOCTYPE html>
<html lang="{{ str_replace('_', '-', app()->getLocale()) }}">
<head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <meta name="color-scheme" content="light dark">
    <meta name="supported-color-schemes" content="light dark">
    <title>{{ __('mail.code.subject', ['server' => $server]) }}</title>
    <style>
        :root { color-scheme: light dark; supported-color-schemes: light dark; }
        @media (prefers-color-scheme: dark) {
            .page { background: #14181b !important; }
            .card { background: #1e2327 !important; border-color: #30373c !important; }
            .strong { color: #f1f4f5 !important; }
            .soft { color: #a6b0b6 !important; }
            .box { background: #28313a !important; }
            .line { border-color: #30373c !important; }
            .link { color: #08b474 !important; }
        }
    </style>
</head>
<body class="page" style="margin:0;padding:0;background:#f2f4f6;-webkit-text-size-adjust:100%">
<div style="display:none;max-height:0;overflow:hidden;opacity:0">{{ $use }} {{ $only }} {{ $works }}</div>
<table role="presentation" class="page" width="100%" cellpadding="0" cellspacing="0" border="0" style="background:#f2f4f6;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif">
    <tr>
        <td align="center" style="padding:40px 16px">
            <table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0" style="max-width:440px">
                <tr>
                    <td style="padding:0 4px 20px">
                        <table role="presentation" cellpadding="0" cellspacing="0" border="0">
                            <tr>
                                <td width="32" height="32" align="center" valign="middle" aria-hidden="true" style="width:32px;height:32px;border-radius:8px;background:#00623d;color:#f8fbf9;font-size:19px;line-height:32px;font-weight:700">R</td>
                                <td class="strong" style="padding-left:10px;font-size:17px;line-height:32px;font-weight:700;letter-spacing:-0.01em;color:#12181c">Rckeep</td>
                            </tr>
                        </table>
                    </td>
                </tr>
                <tr>
                    <td class="card" style="background:#ffffff;border:1px solid #e2e6ea;border-radius:18px;padding:32px 28px 28px">
                        <h1 class="strong" style="margin:0;font-size:22px;line-height:28px;font-weight:700;letter-spacing:-0.02em;color:#12181c">{{ __('mail.code.title') }}</h1>
                        <p class="soft" style="margin:8px 0 0;font-size:15px;line-height:22px;color:#55616a">{{ $use }}</p>
                        <table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0" style="margin:24px 0 16px">
                            <tr>
                                <td class="box strong" align="center" style="background:#f2f4f6;border-radius:12px;padding:20px 0 20px 0.18em;font-family:ui-monospace,'SF Mono',Menlo,Consolas,monospace;font-size:34px;line-height:40px;font-weight:600;letter-spacing:0.18em;white-space:nowrap;color:#12181c">{{ $code }}</td>
                            </tr>
                        </table>
                        <p class="soft" style="margin:0;font-size:15px;line-height:22px;color:#55616a;overflow-wrap:anywhere;word-break:break-word">{{ $only }}</p>
                        <p class="soft" style="margin:8px 0 0;font-size:15px;line-height:22px;color:#55616a">{{ $works }}</p>
                        <p class="soft line" style="margin:24px 0 0;padding:20px 0 0;border-top:1px solid #e2e6ea;font-size:13px;line-height:19px;color:#55616a">{{ $unasked }}</p>
                    </td>
                </tr>
                <tr>
                    <td class="soft" style="padding:20px 4px 0;font-size:13px;line-height:19px;color:#55616a">
                        {{ __('mail.code.footer') }}
                        <a class="link" href="https://rckeep.com" style="color:#00623d;text-decoration:none">rckeep.com</a>
                    </td>
                </tr>
            </table>
        </td>
    </tr>
</table>
</body>
</html>
