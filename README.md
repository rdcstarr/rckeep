<div align="center">

<a href="https://rckeep.com"><img src=".github/readme/mark.svg" width="72" height="72" alt="Rckeep"></a>

# Rckeep

**A cold archive only you can read.**

Keep whole folders or single files for years, on your own S3 storage, encrypted on your Mac before they leave it.

**[rckeep.com](https://rckeep.com)** &nbsp;·&nbsp; [Latest release](https://github.com/rdcstarr/rckeep/releases/latest) &nbsp;·&nbsp; [Run your own account server](api/README.md)

[![CI](https://github.com/rdcstarr/rckeep/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/rdcstarr/rckeep/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/rdcstarr/rckeep?label=release&color=00623d)](https://github.com/rdcstarr/rckeep/releases/latest)
[![macOS 13+](https://img.shields.io/badge/macOS-13%2B-00623d)](https://rckeep.com)
[![AGPL-3.0](https://img.shields.io/badge/licence-AGPL--3.0-00623d)](LICENSE)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/readme/library-dark.png">
  <img src=".github/readme/library-light.png" width="820" alt="The Rckeep window: a list of archives with their dates, sizes and kinds">
</picture>

</div>

## Install

```sh
curl -fsSL https://get.rckeep.com | bash
```

It installs the latest release, on macOS 13 or later, and the app updates itself from then on. There is also a `.dmg` on the
[latest release](https://github.com/rdcstarr/rckeep/releases/latest); macOS asks you to allow that one once.

## How it works

1. **Sign in.** One account sets up all your Macs: with email and password or with Google. Add your S3 storage once: an address, a
   bucket and a key pair. Every other Mac you sign in on opens the same archive.
2. **Drop it in.** Drag a folder or a file from Finder into the window. A folder is archived as a zip or uploaded as it is.
3. **It is encrypted here.** Every file and every file name is encrypted on your Mac, then sent to your own storage.
4. **It is checked, then kept.** An archive shows as uploaded only after the stored copy was checked against the original. Your
   originals are never deleted.

## Who can read it

| Who | What they can read |
| --- | --- |
| You | Everything, with your 24 recovery words: on any Mac, and with plain [rclone](https://rclone.org/crypt/) even if Rckeep is gone. |
| Your storage provider | Nothing. It holds encrypted files with encrypted names. |
| The account server | No files, no storage keys, no recovery words. It holds them encrypted on your Mac, and your files never pass through it. |
| Anyone without the words | Nothing. That includes you: without them nobody can open the archive again. |

The archive is rclone's public `crypt` format over your bucket, so nothing about it depends on this project going on.

## In this repository

| Folder | What it is |
| --- | --- |
| [`app/`](app) | The Mac app: Tauri 2, Rust, React, and a bundled rclone that does the transfers |
| [`api/`](api) | The account service: Laravel and PostgreSQL, holding ciphertext it cannot read. [Run your own](api/README.md) |
| [`web/`](web) | [rckeep.com](https://rckeep.com): Astro, no cookies, no trackers |

To work on the app:

```sh
cd app
npm ci && npm run fetch-rclone
npm run dev          # the interface in a browser, over a made-up backend
npm run tauri dev    # the app itself
npm test && (cd src-tauri && cargo test)
```

## Licence

[AGPL-3.0](LICENSE). Rckeep is an independent project, not affiliated with Apple, Google or rclone.
