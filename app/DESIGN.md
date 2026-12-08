# Rckeep design

Rckeep looks like one of Apple's own macOS apps: Finder's list view, Mail's toolbar, System Settings'
forms, Safari's downloads popover. Restraint is the whole point. An opaque window, system colours, the
system font, hairlines instead of cards, one accent colour used for selection, the default button and
progress. No gradients, glows, glass, hover lift, staggered entrances, marching borders or app-mark tile
in the toolbar. Tokens live in `src/index.css`.

## Window

Opaque; overlay title bar on macOS (`titleBarStyle: Overlay`, hidden title). Light and dark follow the OS.

## Colour

Apple system colours as plain values; there is no palette beyond them.

| Token | Light | Dark |
| --- | --- | --- |
| `--background` (window) | `#ffffff` | `#1e1e1e` |
| `--foreground` (label) | `rgb(0 0 0 / .85)` | `rgb(255 255 255 / .85)` |
| `--muted-foreground` (secondary) | `rgb(0 0 0 / .5)` | `rgb(255 255 255 / .55)` |
| `--tertiary` | `rgb(0 0 0 / .25)` | `rgb(255 255 255 / .25)` |
| `--border` (separator) | `rgb(0 0 0 / .1)` | `rgb(255 255 255 / .1)` |
| `--alt-row` | `rgb(0 0 0 / .035)` | `rgb(255 255 255 / .045)` |
| `--primary` (system blue) | `#007aff` | `#0a84ff` |
| `--selected-inactive` | `rgb(0 0 0 / .08)` | `rgb(255 255 255 / .12)` |
| `--destructive` | `#ff3b30` | `#ff453a` |
| `--success` | `#34c759` | `#30d158` |
| `--popover` (menus, dialogs) | `#ffffff` | `#2c2c2e` |
| `--control` (push button) | `rgb(0 0 0 / .075)` | `rgb(255 255 255 / .12)` |
| `--destructive-text` (red words on a push button) | `#bf0012` | `#ffa19c` |

Red is only for destructive things and failures; green only for "verified".

## Type

`-apple-system, BlinkMacSystemFont, "SF Pro Text", "Inter Variable", "Inter", system-ui, sans-serif`
(Inter is only a stand-in on machines without SF; nothing is bundled). Antialiased.

| Use | Size / weight |
| --- | --- |
| Body, list rows, fields, buttons, menus | 13px / 16px |
| Toolbar title | 13px bold |
| Secondary, column headers, status lines | 11px (headers semibold) |
| Content-unavailable title | 17px semibold |

Sizes and dates use tabular numerals.

## Shape and elevation

macOS 26 shapes: push buttons and toolbar items are capsules (fully round), grouped boxes 10px, dialogs and
alerts 18px, menus and popovers 10px, the selection highlight and list stripes 5pt. Hairlines are 0.5-1px
separators. The only shadow is the menu/popover/dialog one (`0 0 0 .5px` edge plus a soft 28px drop).

## Window chrome

Finder's macOS 26 toolbar: 52pt, everything centred on y=26, content starting at x=92. On macOS the lights are
placed with `trafficLightPosition: { x: 20, y: 38 }` (14pt lights, 8pt apart; tao centres them in a box of
14 + y), so they sit on the bar's centre line. A single-line 15pt bold title on the left (in a browse view a
glass back circle comes first, then the archive name with the path after it in secondary); the count and total
size moved to the status bar. On the right, 8pt between groups and 12pt to the edge: the Update capsule (when
there is an update), a glass group Download | Delete with a hairline between, a glass circle for Transfers
(with its progress ring) and one for Settings, and the search field. The bucket name lives on the Storage page
of Settings. In the browser preview three fake 14pt lights are drawn at the same place.

## Liquid Glass

Every control that floats on the window is Liquid Glass (`liquid-glass` in `index.css`): a translucent fill
(dark `rgb(255 255 255 / .08)`, light `rgb(255 255 255 / .55)`), `backdrop-filter: blur(20px) saturate(180%)`,
a 0.5px edge (white 14% / black 8%), an inner top highlight and a soft shadow. It is used by the toolbar groups and
circles (36pt) and the search field (36pt capsule, 220pt wide, magnifier, "Search" placeholder, clear button once
filled). Push buttons sit on the window and are not glass (see Buttons and fields).

## Library

Finder's list view. A 28pt header with no fill and a hairline under it; labels are 12pt, the sorted column
semibold and in label colour, the others regular and secondary, with 1px separators 14pt tall between
columns and a 9pt chevron at the sorted column's edge. Columns: Name, Added (190pt, "7 Sep 2026 at 23:29",
"Today at 22:11", "Yesterday at ..."), Size (90pt, right-aligned) and Kind (130pt: Folder, ZIP archive, PDF
document, PNG image, Text, Movie, Audio, Document). Browse views have the same minus Added. Name, Added and
Size sort (ascending first, then descending, kept in `localStorage`; default Added, newest first); Kind is a
plain label. The header cells are buttons with a hover caption and `aria-sort`.

Rows are 20pt with a 16pt icon 16pt from the left and the name 6pt after it, 13pt text. Every second row is
filled (dark `rgb(255 255 255 / .045)`, light `rgb(0 0 0 / .035)`), 5pt radius, inset 8pt; the stripes carry on
below the last row to the bottom of the list. Selection has the same shape in `#0058d0` (dark) or `#0063e1`
(light) with white text, and turns gray when the window is not focused. There is no hover fill. Arrow keys
move the selection, Enter opens or previews, Space previews; a click on the empty space or Escape clears it.

A 24pt status bar closes the window with a hairline on top and one centred 11pt line: "5 archives, 498 GB", or
"3 of 5 archives" while searching ("N items" inside an archive).

The right-click menu is styled like a macOS menu: 22pt items, 5pt accent highlight with white text,
hairline separators, Delete last in red.

Empty state: a 48pt line icon in tertiary, "No archives" 17pt semibold, one 13pt secondary line. The
unreachable and failed states use the same view with one Try again button. A search with no match shows the
same view with "No results for “x”".

Drop highlight: a 3px rounded accent inset border on a 6% accent fill over the content area, 120ms fade.

## Rename and convert

The right-click menu (the only way in; there is no visible menu icon, and the toolbar already holds Download and
Delete) shows only what applies: Open or Preview, Download, Rename…, Convert to folder (zip archives) or Convert
to zip (folders and other files), then Delete behind a separator. Return keeps opening.

Rename is Finder's inline edit: the name cell becomes a text field as wide as its text with the name selected; a
file's extension follows it in secondary text and cannot be edited. A live rule and clash check, Return to
confirm, Escape or losing focus to cancel, an unchanged name does nothing. An invalid name gets a red ring and the rule in a small caption under the field; a taken one "This name
already exists". Convert is a macOS alert explaining the steps and the free space needed (twice the size), Cancel
as the default; "not enough space" and "already exists" appear as its red error line. Renames and conversions are
transfers: the popover says "Renaming…", and for a conversion "Converting: downloading / zipping / unpacking /
uploading / verifying" with the sizes while data moves, then "Renamed" or "Converted and verified"; the list
refreshes when either finishes.

## Search

The field filters the shown list by name: contains, ignoring case and diacritics (Unicode NFD with the marks
removed). Cmd+F focuses it, Escape clears it. Inside an archive it filters the current level; entering or
leaving an archive or folder resets it.

## Icons

Two shared components draw macOS's own artwork when the backend can: `FileIcon` (Finder's icon for a folder or
a file extension, an `<img>`) and `SymbolIcon` (an SF Symbol used as a CSS mask, so it takes the text colour).
Both cache their request per key in one module-level promise map, and fall back to the flat SVG icons and the
lucide icons where the backend answers nothing (the browser preview, Linux). Symbols: download
`square.and.arrow.down`, delete `trash`, settings `gearshape`, transfers `arrow.up.arrow.down`, back
`chevron.left`, search `magnifyingglass`, close `xmark`, sort `chevron.up` / `chevron.down`.

## Browsing and preview

- **Browse.** Double-click, Enter or "Open" on a folder or zip archive replaces the list with its contents in
  the same Finder table (Name, Size; folders first, sortable, same stripes and selection). The toolbar gets
  a round Back button before the title; the title is the archive name and the subtitle the path inside it
  ("/" at the top); the Download/Delete capsule is hidden. Double-click or "Open" on a folder goes deeper;
  Back, Backspace or Cmd+[ go up one level, and from the top return to the archive list with its selection
  and sort untouched. Loading is a quiet spinner, an unreachable storage the usual view with Try again, an
  empty folder the "Empty folder" view.
- **Preview.** Space on a selected file, double-click on a file or "Preview" in the right-click menu opens a
  Quick Look-like panel: 85% of the window, 16px radius, a dark dimmed backdrop. The header has the file name
  (truncated, with a caption) and size, an always-visible "Open with the default app" capsule (waiting for
  the copy while it loads) and a round close button. The body is by kind: image (contained on a neutral
  background), PDF (an iframe), text (the first 1 MB, monospaced, no wrapping), audio and video (native
  controls), anything else a large document icon with the default-app button as the default action. A file
  over the limit says so (with Download when the file is a whole archive); other failures are one-line
  messages. Escape, the close button, the backdrop and Space again close it; the decrypted copy is always
  deleted or its fetch cancelled on close. One preview exists at a time.
- The right-click menu shows only what applies: Open (folders, zips), Preview (files), Download and Delete
  (archives), with Delete last behind a separator.

## Updates

The app looks for a newer release at launch and every six hours; a failed check (offline) shows nothing. When
one exists, an accent capsule "Update to 0.2.1" sits at the left of the toolbar buttons, in the library and in
a browse view alike, 32px tall like the round items. While a transfer is queued or running it is dimmed (it
keeps its pointer events so its hover caption can say "Available once the transfers finish") and does
nothing. While downloading it reads "Downloading… 42%" and does not respond; after the download it reads
"Installing…" and the app restarts. A failure turns it into a normal button with red text ("Update could not
be verified" for a signature that does not match, "Update failed" otherwise) and pressing it retries.

The App page of Settings has a grouped row "Version 0.2.0" with a "Check for updates" button and a status line
under the version ("You have the latest version.", "Version 0.2.1 is available." with the Update button
replacing the check button, or a red error line).

## Transfers

Safari's downloads popover: a 320px popover under the toolbar button (opens by itself when a transfer is
queued, closes on an outside click and when the window loses focus or is closed). Each row has a 32px icon, the name, a 4px accent bar, a 11px
status line ("12.4 GB of 482 GB — 56 min left", "Uploaded and verified" with a green check, or the
error in red) and a small circular stop button. "Clear list" at the bottom once anything has finished. Each transfer
has one bar that fills once, from empty to full, across all its steps and never slides back: a waiting transfer shows
it empty, and it pulses gently only while a pass gives no reading of how far it has got. While a transfer is being
cancelled its status line says "Cancelling…" and its bar turns grey (`muted-foreground`) and pulses at the percent it
had, until the row says it was cancelled. The toolbar ring is the same progress of every running transfer, weighted
by size.

## Menu bar panel

The popover under the menu bar icon, in its own transparent window: 320px wide, at most 480px tall (the window follows the
content and the list scrolls inside it). The surface fills the window: `--popover`, 10px radius and only the 0.5px edge
of the popover shadow (the soft drop would be cut by the window), no glass and no animation. Top to bottom, parts
divided by hairlines:

- **Headline**, 16px sides, 14px above and 12px below: a 13px semibold title, up to two 11px secondary lines and, in two
  states, one normal push button under them (Review…, Try again). The first state that is true wins: Rckeep is closing,
  a new Mac waits (its name and when it asked), a transfer failed (and that the original is untouched, for an upload),
  the storage cannot be reached (Try again), a transfer runs or waits (its step and time left, "N more waiting" or "N more
  in progress"; the check says the stored copy is being verified and never a percent), transfers finished (what and when),
  no archives yet, nothing running. What ranks lower stays visible below.
- **Transfer rows**, the popover's own `TransferRow`: running first, then waiting, then finished with the latest on top,
  scrolling inside the panel when there are many.
- **Summary**, only while no transfer is listed: "23 archives, 498 GB" at 13px and "Newest: name, date" at 11px
  secondary, two lines kept in place by "Reading the archive…" while the storage answers (the name gives way to the date
  when the line is too long). Nothing when the storage cannot be read or holds no archive.
- **Footer**, one row: "Clear list", a normal push button, at the left once anything finished, and "Open Rckeep", the
  default push button, at the right.

While Rckeep is closing the panel is the headline alone, with no rows, summary or buttons. Esc hides the panel.

## Buttons and fields

Push buttons are the ones macOS 26 draws in its own alerts, measured there: a capsule 28px tall, 13px medium, 14px side
padding, flat, with no edge and no shadow. Normal (`push-button` in `index.css`) is a tint of what is under it, `--control`,
a little stronger on hover and more when pressed; destructive is the same with red text (`--destructive-text`, which reads
at 4.5:1 on the tint). Default is the plain accent with white text, about 5% and 10% darker on hover and pressed. A
button that waits (`aria-disabled`) does not answer the pointer. A button that carries a mark, such as Google's, captions
itself with its words. Disabled is 40% opacity. Toolbar items are described above. Fields are 22px, 5px radius, 0.5px border with the
system 3px accent focus ring.

Every row of a grouped box is one `<label>` around its field, so a click anywhere on the row focuses it;
the rows of a box share one label column, as wide as its longest label (45% at most, where it wraps), and the fields
start 12px after it, text left-aligned. The upload name is right-aligned instead, so that it ends beside its `.zip`.
Every button captions itself on hover through the shared `Button`.

## Motion

Only popovers, menus, dialogs and alerts fade in with a 0.98 to 1 scale (150ms) and the drop highlight fades (120ms).
`prefers-reduced-motion` removes them.

## Onboarding screens

Apple's setup assistant: no card, no step indicator, no logo. The content is centred in the window at
420px at most: a 56px line icon in system blue (lucide, stroke 1.5), a 22px bold title, a 13px secondary
subtitle, then the form. The window keeps the 52px toolbar with only the app name.

- **Connect** (`HardDrive`, "Add your storage"): only for a signed-in Mac that has no storage yet. A System Settings
  grouped form. One rounded 10px box with a hairline border and a 3% fill; four rows separated by hairlines; the
  label on the left, a borderless field after it (the secret key has a show/hide icon). Under
  the box one status line: a small spinner "Testing…", "The connection works", a green check "Connected", or the
  problem in red with the failing row's label turned red. The connection is tested by itself once all four rows
  are filled. One row closes the form: Log out (red) at the left and Save (default) at the right, there from the start and
  waiting for values that work.
- **Recovery words** (`KeyRound`): a plain 13px warning line with a small orange triangle, a secondary line
  with the hint, then the 24 words in a grouped box in 3 columns (number in tertiary, word 13px medium,
  tabular digits), blurred until the "Show words" push button is pressed. Copy is a normal push button;
  Continue is the default button, bottom-right, and waits for the words to be shown.
- **Confirm** (`ShieldCheck`): three rows "Word no. N" in a grouped box; a wrong one gets a red label, red
  text, a red ring and a red line under the box.
- **Join** (`Link`): the pasted text in a grouped box, the refusal in red under it, Open as the default button. Inside an account the
  subtitle and the refusal say that the words are the bucket's own, which may not be the account's.
- **The way out** (`LeaveButton`): every setup screen that can stop the owner has it at the left of its row of buttons, red: Log out, with its
  question. Where making the archive failed it stands beside Try again.

## Account

The same setup-assistant shape as the onboarding screens; nothing new is drawn. Sign in, Create account and Forgot password are one screen
that changes (`CredentialsForm`), followed by the mailed code, the words, the new password and the browser sign-in steps; each is a `Screen` with a
56px line icon, a title, a subtitle and a grouped box.

- **Sign in** (`UserRound`): one grouped box with Email and Password (show/hide in the row), a link "Forgot password?" under it, Create account
  (normal) and Sign in (default) on one line, then "Continue with Google" and under it "Continue with GitHub", full-width normal buttons with their marks (each only when
  the service has it), and an
  "Own server" disclosure (a chevron and 11px secondary text; the address row, one status line saying
  which server is used, and the way back to the hosted one). Create asks the password twice, says the floor in one 11px line (at least 14
  characters, no short or guessable passwords) and offers "Generate a passphrase": both rows are filled and the phrase is shown once in a
  grouped box with Copy. Forgot password asks Email and the 24 words in one text field. For the hosted service, Sign in and Create end with
  one 11px secondary line, centred above "Own server", saying that an account means accepting the Terms of Use and having read the Privacy
  Policy, each a link button that opens its rckeep.com page in the browser; there is no checkbox.
- **Code** (`Mail`): one centred field, 17px tabular digits spaced out, that takes a paste; Send again is a link that counts down a minute; 11px
  lines say what to do when no mail comes and, on a Mac that has a storage, that its archive keeps working meanwhile.
- **Words and confirm**: the recovery words and check screens above, with the command as a parameter; on a Mac that already has a storage a line
  names "account recovery words" and "this storage's words" and says both must be kept.
- **Google and GitHub** (`Globe`, `MonitorSmartphone`, `KeyRound`), the same steps for both: "Continue in your browser" waits with a spinner line and Cancel; "Approve this Mac" shows
  the six words in a grouped box (3 columns), what to do on the other Mac, the time left, and "Use the 24 words instead" as the default button.
- **Settings**: one 720×520 dialog in the manner of System Settings: a 200pt sidebar of three entries (Account `person.crop.circle`, Storage
  `externaldrive`, App `macwindow`), the selected one in the list's selection colour, and the page to its right under a bold title. It opens
  on Account; the arrow keys move through the sidebar. Account: rows of 44pt with a title, an 11px status line and one button; a state that
  needs the owner (session ended) is red, the rest secondary; GitHub's row follows Google's, in the same shape; notices are 10px-radius boxes with their own buttons; Log out is last, a
  little below them, with no hairline over it. Storage: the connection form edits only the keys: the address and bucket are read-only, one
  11px line above the box says why (an account keeps one storage) and that new keys are tested by themselves, an address that is not
  encrypted ends its row with "Not encrypted", and saving is a Save press after the test passes. App: the version row of Updates, and under it the same legal line for the hosted service.
- **Approval dialog**: a 480px dialog over the library (there are no sheets) with the new Mac's name and time in a grouped box, one text field
  for the six words (spaces, commas, line breaks and any case; a word that is not on the list is named), Deny (red) at the left, Later and
  Approve at the right, and "Type only words shown on a Mac in front of you" always visible.

## Alerts and dialogs

- **Alerts** (delete, unzip): macOS alerts, 280px, centred. A 64px neutral rounded square with a line icon,
  a bold 13px title, 11px informative text and two equal-width capsule buttons side by side. Cancel is the
  default (blue) button; Delete is a normal button with red text. Failure lines appear in red under the text.
- **Dialogs** (upload): centred over the window, 480px wide, 18px radius, a light dim behind,
  fading in with a 0.98 to 1 scale. Grouped-form content, buttons bottom-right (Skip or Close normal, the
  action default). The zip choice is two radio rows in a grouped box. There are no sheets.

## States

| Screen | Loading | Empty | Error | Disabled |
| --- | --- | --- | --- | --- |
| Connect | spinner status line | idle hint line | failure line, row label red | Save until the values work |
| Create | spinner + "Preparing" | n/a | message + Try again | Continue until the words are shown |
| Confirm | n/a | n/a | red row, red line | Open until all three rows are filled |
| Join | button disabled while opening | n/a | invalid / mismatch line | Open until text is pasted |
| Sign in, Create, Forgot | "Sending…" status line | n/a | red line under the box with its sentence | Sign in until both rows are filled |
| Code | "Checking…" status line | n/a | red line, Send again after a minute | Continue until eight digits |
| Approval dialog | "Sent. Waiting…" | n/a | red line, "words did not match", already answered, ended | Approve until words are typed |
| Library | skeleton rows under the header | content-unavailable view | unreachable / failed view + Try again | Download and Delete until a row is selected |
| Upload dialog | "Checking the name" | n/a | rule line, replace notice, start failure | Upload until the name is valid |
| Browse | spinner in the content area | "Empty folder" view | unreachable view + Try again | n/a |
| Preview | spinner + file name | n/a | message (too large, not found, unreachable, other) | open button until the copy exists |
| Update | n/a | no button | red button, retry on press | dimmed while transfers run |
| Transfers | empty bar while waiting | button hidden | red error line | stop button once pressed |
