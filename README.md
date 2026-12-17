# Lumen

A very light, single-window browser for Windows 11 (icon: neon orbit "L"). Light and dark themes (or follow Windows). Rust + WebView2 (the Edge engine already on Windows 11). One small .exe, no bundled Chromium. The browser chrome can be a left sidebar (default) or a classic top tab bar like Chrome, Firefox and Edge. The UI uses a restrained, Apple-inspired design with the system sans-serif font; JetBrains Mono is embedded in the exe for addresses, code and technical text.

## Build (Windows 11)

1. Install Rust: https://rustup.rs  (choose the default MSVC toolchain; it will ask you to install the VS Build Tools)
2. In this folder:

```
cargo run            # debug build, F12 opens devtools
cargo build --release
```

The binary is `target\release\lumen.exe`. Lumen opens no console window in any build (double-click the exe to launch it with nothing else on screen; `cargo run` still keeps the terminal you ran it from). If it ever closes unexpectedly, the reason is in `%LOCALAPPDATA%\Lumen\crash.log`. WebView2 Runtime ships with Windows 11, nothing else to install.

## Keys

| Key | Action |
|---|---|
| Ctrl+L | address / search (focus the field) |
| Ctrl+T / Ctrl+W | new / close tab |
| Ctrl+Shift+T | reopen closed tab |
| Ctrl+Shift+N | private tab |
| Ctrl+Tab, Ctrl+Shift+Tab, Ctrl+1..9 | switch tabs |
| Ctrl+D | bookmark page |
| Ctrl+Y / Ctrl+Shift+B | history / bookmarks panel |
| Ctrl+B | fold the sidebar away |
| Ctrl+, | settings |
| Ctrl+Shift+L | fill the saved login for this site (or open the password manager) |
| Ctrl+Shift+E | split view on / off |
| Ctrl+Shift+R | reading mode (press again to leave) |
| Ctrl+Shift+H | hide an element on this site for good (click it; Esc cancels) |
| Ctrl+Shift+U | restore everything hidden on this site |
| Ctrl+F, Ctrl+P, Ctrl +/-, F5, Alt+Left/Right | handled natively by WebView2 |

Right-click a pinned tab to unpin it. Middle-click closes a tab.

## How it stays light

- One event loop that sleeps until something happens: ~0% CPU idle.
- A tab gets a webview (renderer process) only when you first select it. Restored tabs cost nothing.
- Background tabs unused for 15 minutes are put to sleep (webview dropped, title and URL kept).
- While a page is showing, the browser's own UI layer shrinks to just the sidebar, so the page isn't drawn over a second full-window layer.
- Hidden tabs also ask WebView2 to trim their memory (Windows).
- Tab icons are fetched by Lumen itself (https only, no cookies, 24 KB max, never a private or local address, redirects checked at every hop), cached in `icons.json` (150 sites), and handed to the sidebar as small embedded images. Private tabs fetch and store nothing. No extensions, no sync, no telemetry. The only background work is a 60-second timer and an update check every 6 hours (switch it off in Settings).
- Release profile: size-optimised, LTO, stripped, panic=abort.

## Files (in %LOCALAPPDATA%\Lumen)

`settings.json` (all of these are also in the Settings panel; search URL with `%s`, default Google; Bing is `https://www.bing.com/search?q=%s`, Yahoo is `https://search.yahoo.com/search?p=%s`. Also `sleep_minutes` (0 = never), `adblock` (off by default), `allow_risky_downloads`), `session.json`, `history.json`, `bookmarks.json`, `hidden.json`, and `WebView2\` (cookies and site data). Private tabs write nothing.

## Layout: sidebar or top tab bar

Settings > Appearance > **Toolbar style** switches between:

- **Sidebar** (default): tabs, the address field and all tools on the left.
- **Top bar**: a horizontal tab strip and toolbar at the top, like most browsers. Buttons and panels move into the top strip and full-window pages; the sidebar is gone.

The choice is saved in `settings.json` under `layout`. Ctrl+B folds the sidebar only in sidebar mode.

## Colors (Settings > Advanced > Custom colors)

Settings > Appearance has only **Light**, **Dark** and **Follow Windows**; Lumen is designed as a monochrome interface and doesn't need more. If you want more:

For people who don't want to touch files: pick a preset (Paper, Ocean, Forest, Rose, Graphite, Neon) or set four colors yourself with the color pickers: accent, background, sidebar, text. Everything else (borders, hover, muted text) is worked out from those. Changes show live. Lumen refuses color combinations that are hard to read (so you can't lock yourself out of the UI), and **Reset colors** goes back to the default. Websites keep their own colors; use Appearance > Theme for the light/dark preference sites see. The choice is saved in `settings.json` under `colors` (delete that line to reset by hand).

## Passwords (built-in password manager)

The **Passwords** button opens your vault. First time: choose a master password (10+ characters). **It cannot be recovered**; forget it and the vault is gone. Full details and limits are in [SECURITY.md](SECURITY.md).

- **Storage:** one encrypted file, `%LOCALAPPDATA%\Lumen\vault.json` (plus `vault.json.bak`, the previous version). Argon2id (64 MiB, 3 passes) turns the master password into a key; XChaCha20-Poly1305 encrypts everything, including site names and usernames. The key settings are bound into the authentication tag, so any change to the file or its settings makes it refuse to open (tested). Back it up by copying the file.
- **Locking:** locks itself after 1, 5, 10 (default), 30 or 60 idle minutes (Settings), on **Lock**, and when Lumen closes. After 3 wrong master passwords it refuses attempts for 5 seconds, doubling up to 5 minutes. Unlocked logins live in memory only, in buffers that are wiped.
- **Saving after you sign up or sign in:** when you submit a login form on an https page (normal tab), Lumen asks *Save / Not now / Never here*. In Settings you can switch on **Save new logins automatically**: then a brand-new login is added silently (with a small notice) while the vault is unlocked. A *changed* password is always asked about, and nothing is ever saved on private tabs or http pages. If the vault is locked, the prompt lets you type the master password right there.
- **Filling:** click a login field and pick from the saved-login list that appears, or press **Fill** / Ctrl+Shift+L. Only on an https page in a normal tab, and only when the page's address equals the saved site (a leading `www.` is ignored; no subdomain guessing). It never presses the sign-in button. The list is Lumen's own popup in a closed shadow root, so page scripts cannot read your saved logins; a password is written into the page only after you pick it (then the page can read it, as with every password manager). **Fill saved logins automatically** in Settings fills the first login as a page opens (off by default). When a login page is detected the sidebar also offers the matching logins.
- **Managing:** search, add, edit, delete, show, copy username or password (the clipboard is cleared after 20 seconds), generate a random password (choose length and character types), import a CSV from Chrome, Edge or Bitwarden, change the master password, delete the vault.

Honest limits: this is a simple local vault, not a full password service. No sync between PCs, no phone app, no breach alerts, no recovery. A page's own scripts can see a password once it is filled in (true of every password manager), which is why filling is manual and exact-host. Malware running as you can read memory or log keystrokes while the vault is unlocked. For your most valuable accounts, a dedicated manager such as Bitwarden or KeePassXC with two-factor sign-in is still the safer choice.

## Split view

**Ctrl+Shift+E**, the **◫** button, or right-click a tab > *Open beside current tab*. Two pages show side by side; click a page (or the colored bar above it) to work in it, and the address bar follows. **Swap sides** and **Exit split** are in the sidebar. Choosing another tab replaces the page in the active side. Closing either tab ends the split. With one tab open, Ctrl+Shift+E opens a new blank tab beside it.

## Site looks: force dark mode and your own site colors

The **◐** button next to the address bar controls how the current site looks. The choice is saved per site (`sites.json`) and applies instantly, no reload:

- **Use my default**: follows Settings > *Force dark mode on websites* (off by default).
- **Never change this site**: exempts a site from the global dark mode.
- **Dark (inverts the page)**: turns light pages dark. Images and video keep their colors, and pages that are already dark are detected and left alone.
- **My colors**: pick a page background, text and link color (or a preset: Night, Sepia, Paper, Terminal, Contrast). *Recolor everything on the page* is the stronger version that also recolors boxes and panels.

Lumen refuses color sets that are hard to read. The button lights up on sites that have a look. Settings > Site looks can **export** all your site looks to `Lumen site looks.json` (to share or back up), **import** one, or reset everything. Imported files are validated and can only contain modes and colors.

Honest limits: dark mode is a color inversion done by the page, not a real dark theme, so some sites look a little off and very heavy pages can scroll slower. Switch such a site to "Never change this site". Only the main page is changed, not embedded frames.

## Tab groups and decks

Right-click a tab: **New group with this tab**, **Move to** an existing group, **Remove from group**, Pin, Close. Groups show in the sidebar as a colored, collapsible folder (click its name to fold it). Right-click a group header to rename it, ungroup it, close its tabs, or:

- **Save as deck**: stores the group's pages under its name and keeps the tabs open.
- **Stash as deck**: same, then closes the tabs to free memory.

The **Decks** button lists your decks; click one to bring the whole group back (tabs come back asleep, so it costs nothing until you click them). Links opened from a grouped tab join the same group. Private tabs and pinned tabs can't be grouped. Groups are remembered between runs; decks live in `decks.json` (up to 50, 100 tabs each).

## Notes for websites

The **✎** button next to the address bar opens a note for the site you're on (one note per site, up to 5000 characters). Start a line with `[ ]` for a task and `[x]` when it's done. The button lights up when a site has a note, and (if "Show my site notes when I visit" is on in Settings) a reminder appears in the sidebar each time you open that site. The **Notes** button lists every note. Notes live in `notes.json` on your PC only; Erase everything removes them.

## Sharing a color theme

Settings > Advanced > **Export theme to a file** writes `Lumen theme - <name>.json` to your Downloads folder. Send it to anyone; they use **Import theme from a file**. A theme file only contains four colors and the light/dark setting, it is checked for readability on import, and it can't run anything.

```
{ "lumen_theme": 1, "name": "My theme", "mode": "light",
  "colors": { "accent": "#2563eb", "bg": "#ffffff", "side": "#f5f6f8", "text": "#1f2430" } }
```

## Dark mode

Settings > Appearance: Light (default), Dark, or Follow Windows. It switches the browser chrome and also tells web pages your preference, so sites with a dark style use it.

## Memory saver mode (off by default)

Settings > Memory saver mode passes WebView2's low-end-device flag after a restart. It cuts memory but caps the JS heap near 256 MB, which slows or breaks heavy sites and hurts benchmark scores. Leave it off unless you are short on RAM.

## Scripts (off by default)

Settings > Run my own scripts, then the Scripts button. A script is a plain .js file saved in `%LOCALAPPDATA%\Lumen\scripts`. Write it in the built-in editor (Ctrl+S saves).

```
// @name My script
// @match https://*.example.com/*
document.title = "[Lumen] " + document.title;
```

Rules:
- Each script must have `@match` lines naming real sites. `*://*/*`, `https://*/*` and `*.com` are refused.
- It runs after the page loads, in that page only. It cannot reach the browser, history, bookmarks or other sites' data.
- By default the first time a script wants to run on a site you get a prompt in the sidebar: Allow once, Always here, or Block. Click a site chip in the Scripts panel to forget a choice. This prompt can be turned off in Settings.
- Optional unlock password (Settings): when set, it is required to open the Scripts panel, change script settings, or clear/erase data. It unlocks for 10 minutes, locks out for 30 s after 5 wrong tries, and is stored only as a salted PBKDF2-SHA256 hash (600,000 rounds). It cannot be recovered; to reset it delete `lock.json`, which anyone with access to your Windows account can do, so it protects against casual use and other people at your keyboard, not against someone who controls your account.
- A script you approve can still read or change whatever is on the page it runs on. Only run scripts you wrote or fully understand.

## Settings and clearing data (Ctrl+,)

Settings opens as a full page with its own navigation (Appearance, General, Privacy & security, Passwords, Scripts, Updates, Advanced, About) and a search box, like other browsers. It holds the theme and layout, ad blocker on/off, memory saver, scripts, unlock password, search engine (Google, Bing, Yahoo), tab sleep time, risky downloads, custom colors (Advanced) and three clear buttons, each needing a second click to confirm:

- **Clear cache, cookies and site data** (signs you out of sites)
- **Clear history**
- **Erase everything** (the above plus bookmarks, hidden elements and open tabs; settings stay)

Lumen has no built-in password manager. After clearing cookies, sign back in with whatever password manager you already use (a desktop app or your phone).

## Security

A written review with findings, fixes and known limits is in [SECURITY.md](SECURITY.md); `cargo audit` is clean for the Windows build.

- **Pages can't drive the browser.** Web pages can post messages to the browser, so every tab message must carry a per-launch random secret that only the real key handler knows, come from the visible tab, and be a known shortcut. Synthetic (script-made) key and click events are ignored.
- **Only http and https.** Typed addresses, restored sessions, history and page navigations are limited to http/https (plus about:blank and blob: for downloads). `file:`, `javascript:`, `data:` and app-launching schemes are refused.
- **Browser UI is locked down.** It is served from inside the exe with a strict Content-Security-Policy (no network, no external anything), can't be navigated away, and gets no permissions.
- **Downloads** land in your Downloads folder without overwriting existing files. Executable and script types (.exe, .msi, .bat, .ps1, .js, .lnk ...) are blocked by default; set `allow_risky_downloads` to true in settings.json to allow them. WebView2's SmartScreen stays on.
- **Pop-ups:** a window.open pop-up with a size (what "Sign in with Google" and other OAuth buttons use) opens as a real window so the page that opened it can hear back; plain links open as a tab. Real pop-ups are limited to 3 per 10 seconds. MIDI, motion sensors, local-font enumeration and window-management permissions are always denied; camera, microphone, location and notifications keep WebView2's own per-site prompt.
- **Plain HTTP pages** turn the address field amber.
- **Build hardening:** Control Flow Guard and overflow checks on, devtools only in debug builds, four small dependencies, `Cargo.lock` included (run `cargo audit` now and then).
- **Patches:** the web engine is the Evergreen WebView2 runtime, which Windows updates by itself. Keep Windows Update on.

## Publishing updates (GitHub auto-update)

Lumen can update itself from your GitHub Releases. Only builds **signed with your private key** are ever installed, so a stolen GitHub login or a hacked network can't push code to your users.

One-time setup (on your PC):

```
pip install cryptography
python tools/keygen.py
```

1. That writes `assets/update_pub.key` (public, commit it) and `lumen_update_private.b64` (**private, never commit or share**; it is already in `.gitignore`). Back the private key up in a password manager. If you lose it, installed copies can never be updated; if it leaks, anyone can push code to your users.
2. Create the GitHub repo. In `src/update.rs` set `DEFAULT_REPO` to `"your-user/your-repo"` (for testing you can use `"update_repo"` in `settings.json` instead).
3. In the repo: Settings > Secrets and variables > Actions > New secret named `LUMEN_SIGNING_KEY`, value = the text inside `lumen_update_private.b64`.
4. Push the project. To release: raise `version` in `Cargo.toml` (e.g. `0.2.0`), commit, then `git tag v0.2.0` and `git push --tags`. The workflow in `.github/workflows/release.yml` builds, signs and publishes `lumen.exe` and `lumen.exe.sig` to a Release.
5. Your very first copy for users must be built **after** step 1 and 2 (it carries your public key and repo). Give people that `lumen.exe`; put it somewhere writable like `%LOCALAPPDATA%\Programs\Lumen\` (not Program Files).

What users get: a few seconds after start, then every 6 hours, Lumen asks GitHub for the latest release (nothing else is sent). If it is newer it downloads the exe, checks the signature, and keeps it ready. The sidebar shows **Restart now / Later**, and otherwise the update is installed the next time Lumen starts. Settings > Updates has a manual check and an off switch. The signature covers the version and the file's hash, so an old build can't be replayed as a new one. The previous exe is kept as `lumen.old` until the next launch; if a bad release ever fails to start, rename `lumen.old` back to `lumen.exe`. It relies on `curl.exe`, which ships with Windows 10 and 11.

## Measuring performance honestly

- Task Manager > Processes: expand the **Lumen** group. The Lumen process alone is only the Rust shell; the real cost is the `Microsoft Edge WebView2` processes under it. Add them up.
- Benchmarks (Speedometer etc.): use the same power mode (plugged in, "Best performance"), close other apps, let the PC cool, run 3 to 5 times and compare the median. A swing from 17 to 30 usually means CPU throttling or background load, not the browser.
- If a benchmark page reports a JS heap limit near 256 MB, memory saver mode is on.

## If a sign-in still misbehaves

- Turn off the ad blocker in Settings (it hooks script and request loading and can interfere with login widgets).
- Sites that use a full-page redirect to Google should work like any browser. Google can refuse sign-in to Google's own pages from "embedded" browsers; if you see a "this browser may not be secure" message, that is Google's policy, not a Lumen bug.
- Tell me what you see (blank pop-up, endless spinner, error page) and on which site.

## Known limits

- The ad/tracker blocker (opt-in) blocks about a hundred well-known ad, analytics and tracking servers at the network level, so blocked requests never load and nothing runs inside your pages. It can't block ads served from the same site as the content (for example video ads on YouTube), and it only hides a few common empty ad boxes. The list is `assets/hosts.txt`; add domains and rebuild.
- Web pages keep their own fonts; JetBrains Mono is the browser's UI font.
- No tab drag-reordering yet.
