# Lumen security notes

What Lumen protects, how, and what it does not protect. It reflects a review of the browser's own code (page-to-browser messages, the
browser UI, downloads, network fetches, data files, the updater) and of the password vault. Boreal, a fork of Lumen, did its own
review; every finding from it that applies here is listed below.

## Password vault

| | |
|---|---|
| File | `%LOCALAPPDATA%\Lumen\vault.json` (plus `vault.json.bak`, the previous version) |
| Key | Argon2id, 64 MiB memory, 3 passes, 1 lane, random 16-byte salt, from the master password |
| Encryption | XChaCha20-Poly1305, random 24-byte nonce, a new nonce on every save |
| Integrity | the KDF settings and salt are bound into the authentication tag, so changing them (a downgrade attempt) makes the vault fail to open |
| In memory | the key and decrypted entries exist only while unlocked, in buffers that are wiped when dropped (Lock, auto-lock after 1/5/10/30/60 idle minutes, exit) |
| Wrong guesses | Argon2 makes each guess cost ~0.3 s; after 3 wrong tries the vault locks out for 5 s, doubling up to 5 minutes |
| Hostile files | a damaged or edited vault cannot make Lumen allocate more than 512 MiB or run more than 12 passes |
| Minimum master | 10 characters; there is no recovery, by design |
| UI exposure | lists contain site and username only; a password reaches the UI page only when you press Show, Copy or Edit on that entry |
| Autofill | only on your click, only on an https page in a normal (not private) tab, only when the page host equals the saved host (a leading `www.` is ignored; no subdomain or "same company" guessing), never submits |
| Save prompt | a login form submit in the top frame of an https, non-private tab is reported to the browser (not to other scripts), which asks before saving; "Never here" is remembered per host. The optional **Save new logins automatically** setting (off by default) skips the question only for a brand-new login, never for a changed password |
| Clipboard | Copy clears the clipboard after 20 s by writing an empty value (it cannot check whether you copied something else in between) |

Limits you should know about:

* Anything on the page can read a field after it has been filled. That is true of every password manager. This is why autofill is manual and exact-host.
* The master password travels from the browser's UI page to the vault as text. Lumen wipes the copies it owns afterwards, but the web engine's own message buffers are outside its control, and malware running as you can read process memory. A vault does not defend a machine that is already compromised.
* The clipboard can be read by other programs while a password is on it.
* Windows may write memory to the page file. Lumen does not lock pages.
* There is no sync. CSV import exists for moving in; the exported CSV a browser gives you is unencrypted, so delete it afterwards. Back up `vault.json` yourself (it is safe to copy; it is encrypted).
* Automatic saving can store a mistyped password as a new login. It never overwrites an existing one, and you can delete it in the vault.

## Review findings and what changed

| # | Finding | Severity | Status |
|---|---|---|---|
| 1 | The browser UI's message handler accepted messages from any document inside the UI webview. There are no frames there today (`frame-src 'none'`), so nothing could exploit it, but one mistake later would have been a full takeover. | Medium (latent) | Fixed: messages are accepted only from Lumen's own page |
| 2 | Tab icons were loaded by the UI page straight from URLs a website chose (http allowed, any address), so a site could point its icon at a device on your own network, and the request came from the browser UI. | Medium | Fixed: Lumen fetches icons itself; https only, no cookies, 24 KB max, the host must resolve only to public addresses, redirects are followed by hand and every hop is checked; the UI only ever receives small embedded images |
| 3 | The page-side helper scripts (shortcuts, icon and login reporting) looked up the browser channel on first use, so a page could have replaced it first and read the per-launch secret, then forged shortcut messages such as close tab or new tab. | Medium | Fixed: the channel is captured before any page script runs |
| 4 | "Hide element" save messages were accepted whenever a pick was in progress, with no secret. | Low | Fixed: a one-time token created when you start picking |
| 5 | Download blocking looked at the file extension only. Windows ignores trailing dots and spaces (`a.exe.` is `a.exe`) and treats `:` as an alternate data stream. | Medium | Fixed: names are normalised, names containing `:` are blocked, and the blocked-type list grew (scripts, shortcuts, installers, macro-enabled Office files, disk images and more) |
| 6 | Blocked requests in the ad/tracker blocker could make a page's own scripts fail. | Low (reliability) | Not applicable: Lumen blocks at the network level and returns a normal 403, no script hooks |
| 7 | The UI page was served without clickjacking and referrer headers. | Low | Fixed: `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer` |
| 8 | The UI page's content policy allowed images from any website. | Low | Fixed: images only from itself and embedded data |
| 9 | Pop-up windows created for sign-in flows are plain WebView2 windows without Lumen's navigation checks. | Low | Accepted; limited to 3 per 10 s, https or http only |
| 10 | History, bookmarks, notes and the session file are stored unencrypted under your Windows profile (same as most browsers). Notes can hold sensitive text. | Info | Documented. Put secrets in the vault, not in notes |
| 11 | Plain `http` pages are allowed (the address bar turns amber). | Info | Passwords are never filled or offered for saving on http pages |
| 12 | A dependency audit found known problems: `serde_json` (3 advisories, including a stack overflow when parsing untrusted JSON), `curve25519-dalek` (AVX-512 backend), `cookie`, and yanked `serde` releases. | Medium | Fixed: updated to patched versions (`serde_json` 1.0.157, `ed25519-dalek` 3, `cookie` 0.18.4, `serde` 1.0.230) |

Also in place from earlier work: page messages need a per-launch secret and must come from the visible tab (or the other split pane); only
http/https can be navigated or opened (no `file:`, `javascript:`, `data:`, app links); updates are installed only if signed with your key
(the signature covers the version and the file hash); script, site-look and theme files are validated before use; every file the browser
writes is size-capped.

Checked and found fine: no `unsafe` code in Lumen; no `innerHTML` with browser or web data (everything is inserted as text); strict
Content-Security-Policy on the UI page; icons are identified by their bytes, not by file name or server header.

## Dependencies

Run `cargo audit` before each release (`cargo install cargo-audit`). Last run on this tree (323 crates, RustSec database):

* No known vulnerabilities.
* Two warnings remain, `glib` 0.18.5 (unsound iterator) and `proc-macro-error` (unmaintained). Both come only from the Linux GTK stack that `tao`/`wry`
  use on Linux; neither is part of the Windows build (`cargo tree --target x86_64-pc-windows-msvc -i glib` finds nothing).

The audit looks for known problems in dependencies. It cannot find new bugs in them or in Lumen itself.

## Reporting a problem

Lumen is a personal project. If you find something, open an issue or message the maintainer; please do not post exploits publicly first.
