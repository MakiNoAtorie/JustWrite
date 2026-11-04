# Web companion

Specification, written 2026-11-02 against `main` at `8061f55`.

## Status

The three phases below are built, and checked in the built-in browser of the desktop app against
a local server (`tools/web-check.sh` and by hand). They have never yet run on a phone: the Things
to check below are still open.

## Why

The iOS shell in `ios/` works, but a build signed with a free Apple ID runs for seven days and
must then be installed again. A page in Safari, added to the home screen, never expires and needs
no Xcode. The Rust library the phone shell calls stays as it is; only the shell is replaced.

## Scope

A companion for one author: edit the manuscript on the go, in a project that syncs with the
desktop through the Nextcloud connection that already works. Nothing fancy.

* **In:** connect to Nextcloud, pick a project, list chapters and note pages with word counts,
  edit raw text (`*`, `**`, `$$` shown as typed), add a chapter or a page, rename, move up or
  down, delete, next and previous chapter, find in the project, a reading view with notes
  hidden or shown, the typography rules of the project applied on save, sync with merge, and
  writing with no connection.
* **Out:** export, import, preview, concealed markers, spelling, review comments, snapshots on
  demand, word goals, history screens, parts, splits, settings forms, OneDrive and Google Drive.
  The `ios/` folder stays as it is; nothing is removed.

## Design

```
Safari on the phone (web/index.html, no framework, no build step)
  Connect · Projects · Chapters · Editor · Reading · Find
        |  HTTP, JSON in and out, POST /<token>/api/<call>
justwrite-web (src/bin/web.rs, a second binary of this crate)
  std TcpListener, one thread per request, one open project behind a lock
        |  Rust calls
src/mobile.rs   Session: open, read, write, sync, merge (existing), plus the calls below
jw, history, cloud, core/notes, core/typography (existing)
```

The server is "the phone", running on the Mac (or any machine with a Rust build). It keeps its
own copy of the project in its own data folder and syncs it with the cloud file, exactly as the
iOS shell did. The desktop app is the other device; it must save the project to the cloud as
before. Both can run on the same Mac because their working copies are in different folders.

### The server

* **Binary** `justwrite-web`, `src/bin/web.rs`, about 150 lines. It links the library; it never
  touches `ui`, `render`, `export` or `import`.
* **HTTP** is hand-written on `std::net::TcpListener`, as the OAuth listener in `cloud.rs`
  already is: one phone, a few requests a minute. A request is read up to its `Content-Length`;
  the reply is `200` with `application/json`, or the page, or `404`. No crate is added. The token
  is checked on the request line, before a header is read: a stranger's request gets `404` and
  nothing more. Headers past 64 KB, or a body past 32 MB, drop the connection; a body with
  `Transfer-Encoding` (chunked) gets `411 Length Required`.
* **Address**: `--listen 0.0.0.0:7272` by default; `--listen 127.0.0.1:7272` behind a reverse
  proxy.
* **Token**: a random 32-character secret made on the first start, kept in `<data>/token`, printed
  at every start as the full address to bookmark: `http://<host>:7272/<token>/`. Every request
  whose path does not start with `/<token>/` gets `404`. The file is the owner's alone (`0600`).
  Over Tailscale or the home network that is enough; on the open internet put it behind HTTPS.
* **Plain HTTP**: on the home network the app password (at Connect), the token and the text go
  over the air in the clear, readable by anyone on that network. Tailscale encrypts them between
  the devices; `tailscale serve` (below) adds HTTPS on top.
* **Data folder**: `<data_directory>/web` (`JUSTWRITE_DATA` respected), so the server's working
  copies, `cloud.json` and `projects/` never touch the desktop's.
* **The app password in a file**: the desktop keeps it in the keyring under the name `cloud`.
  The server keeps it in `<data>/secret`, owner-only, beside the token (`cloud::set_secret_file`
  at start): a headless Linux server has no secret service, and on the Mac the Keychain asks the
  user before a second program reads an item another program made, which a launchd agent has no
  one to answer.
* **One session**: the binary holds its own `Mutex<Option<Session>>`, as the C side of
  `mobile.rs` does (that global is private to it); a request waits for the one before it. A sync in progress makes a `write` wait, which is the "editor takes no text
  while a sync runs" rule of the iOS shell, enforced on the server instead.

### Calls

Every call is `POST /<token>/api/<name>` with a JSON object of its arguments and answers
`{"ok": …}` or `{"error": "…"}`, the shape `mobile.rs` already uses. Existing calls are kept as
they are; the new ones are added to `Session` and used by the web server only (the C functions
of the iOS shell need not grow).

| Call | Arguments | Does | State |
| ---- | --------- | ---- | ----- |
| `connect` | server, user, password | `cloud::connect_with_password` | exists |
| `projects` | | cloud folder plus the projects already here | exists |
| `open` | name | fetch or link, then open with `force`; then one `sync` | exists |
| `tree` | | id, title, section, part, words, in reading order | exists |
| `read` | id | display text, notes between `$$` | exists |
| `write` | id, text, base? | see "Write and the offline draft" below | extend |
| `add_chapter` | title | at the end of the manuscript; numbered if empty | exists |
| `add_page` | title | `Node::page` at the end of the Notes section; numbered if empty, as the desktop does (`next_note_title` moves from `ui/project.rs` to the tree, beside `next_chapter_title`) | new, 8 lines |
| `rename` | id, title | `Project::rename` | exists |
| `move` | id, up (`true`/`false`) | `tree.locate(id)`, then `Project::move_node` one place within the same parent (`move_node` counts the index before the move: up is `i - 1`, down is `i + 2`); at the end: nothing | new, 12 lines |
| `delete` | id | `Project::delete`; the history keeps the text | new, 3 lines |
| `find` | query | every chapter and page read; case-insensitive substring; for each hit the item id, title, and the line it is on, at most 200 hits | new, 15 lines |
| `sync` | | the sync round; returns `changed` and `message` | exists |
| `close` | | sync, then close | exists |

**Write and the typography pass.** `write` runs the project's own rules over the lines the page
changed before storing them: for each such line, each character is replayed through
`typography::on_type` with the text before it, the project's `language` and `typography`
switches, and the `Replacement` is applied. That gives smart quotes, `--` to an em dash, `...` to
an ellipsis and the Spanish dialogue dash, the same as the desktop produces while typing. The
iOS keyboard curls most quotes itself; the pass catches the rest and the dashes.

A changed line is one not in the reference text (`base` when the page sends it, else the
chapter as stored). The pass is not safe to run over the whole chapter: `---` would become
`—-`, the digit rule turns `‘1984’` into `’1984’`, and old straight quotes in a paragraph the
author never touched would become phone changes that conflict with the desktop's. A scene break
(`prose::is_scene_break`) is never touched, changed or not.

Then `notes::to_neutral` and `write_text`, as now. The reply is
`{words, text, sent, merged, draft, draft_id}`: `text` is the chapter as `read` gives it after
the write (the round trip through `to_neutral` is not always the identity, so this is the page's
next base); `sent` is the page's text after the pass and before any merge (equal to `text` on a
plain write); `merged`, `draft` and `draft_id` are below.

**Write and the offline draft.** `write` takes an optional `base`: the text the page had read
from the server before the author started editing. With no `base`, or when the chapter's text on
the server equals `base`, it is a plain write. When they differ, the desktop changed the chapter
in a sync meanwhile; the server runs `history::merge::merge3(base, server, draft)`:

* a clean merge is stored and the reply says `merged`;
* a conflict (`None`) stores nothing over the server's text; the draft goes into a new page in
  the Notes section titled "Phone draft: <chapter title>", and the reply gives its title as
  `draft` and its id as `draft_id`. Nothing is lost and the author sorts it out on the desktop.
* a chapter deleted on the desktop (its id no longer in the tree) is a conflict too: the draft
  goes into a new page titled "Phone draft", and `text` is the draft as stored there.

**A draft sent twice.** iOS can freeze the page after its `keepalive` write lands and before the
reply comes; the page then sends the same draft again with the same old base. If the desktop
changed the chapter in between (a paragraph deleted), `merge3` would put the paragraph back. The
`Session` keeps, for each id, the text last taken from the page; a `write` of exactly that text
stores nothing and answers the chapter as it is now (`merged: false`, no `draft`). `delete`
forgets the id.

**Typed on while a write went.** The page keeps the newer text as its draft, with `sent` as its
base: the next write merges against what the server holds now, whether that is a merge, a
change from the desktop, or the plain write. After a conflict the newer text follows the
draft to its new page (base `sent`), and the editor shows the chapter as the server has it.

### The page

`web/index.html`, one file, embedded in the binary with `include_str!`, about 450 lines of plain
HTML, CSS and JavaScript. The colours and the Libertinus font of the Swift `Theme` (the fonts
are served from `assets/fonts` by the same binary). Light and dark with the system.

| Screen | Holds |
| ------ | ----- |
| Connect | server, user, app password; the footer about Nextcloud app passwords. Shown once. |
| Projects | the names from `projects`; a tap opens one. |
| Chapters | Manuscript, then Notes, with part names as group headings and word counts; "+ chapter", "+ page"; a long press (or a "…" button) on a row: rename, move up, move down, delete (asks twice). The total word count at the bottom. |
| Editor | a `textarea` with the raw text; the toolbar of the Swift editor: italic, bold, brackets `[_______]`, note, quote, new scene, each wrapping the selection; previous and next chapter; "Read". |
| Reading | the block parser of `Reading.blocks` in `Project.swift` ported to JavaScript (prose, scene, name, quote); `*italic*` and `**bold**` set; notes muted, or hidden by a toggle. |
| Find | a box; hits as item title and line; a tap opens the chapter with the editor scrolled to the line. |

A notice line at the top shows the message of a sync or an error; a tap removes it.

**Saving.** The editor writes after two seconds of no typing and when the chapter is left. When
the page is hidden (`visibilitychange`), it writes the open chapter with `fetch(…, {keepalive})`
and then calls `sync`. When the page is shown again it calls `sync` and reloads the open
chapter if the round says the text changed. Buttons that change the tree call `tree` again
after.

**Home screen.** A `manifest.json` and the `apple-mobile-web-app-capable` meta make "Add to
Home Screen" open the page full screen with its own icon, from `assets/`.

### Offline

The page keeps working with no connection, for editing only.

* A **service worker** caches the page, the fonts and the manifest, so the icon on the home screen
  opens the app with no server. Browsers run a service worker only over HTTPS or on
  `localhost`: over plain `http://` on the home network there is none, and the icon does not
  start with no server. Drafts still work once the page is loaded, since they are in
  `localStorage`. `tailscale serve --bg 7272` on the Mac gives the page an HTTPS address
  (`https://<mac>.<tailnet>.ts.net/<token>/`), and with it the offline start.
* **Cache**: the last chapter list, and every chapter the author has opened, stay in
  `localStorage` as `{id, base}`. Offline, the Chapters screen shows the cached list and only
  the cached chapters open.
* **Drafts**: every edit is written to `localStorage` first, one key per draft (`draft:<id>`,
  holding `{project, base, text}`), and then sent to the server. A draft is read from storage
  when it is needed, never from a copy made at load, so two tabs do not write over each other's. A draft is removed only when the server answers `ok` to its write. A
  failed send leaves the draft and shows "Offline, kept on the phone" in the notice line.
* **Back online**: on page show, on a successful request, and on the browser's `online` event,
  the page sends every draft it holds with its `base`. The server does the plain write or the
  `merge3` described above. A chapter opened while a draft for it exists shows the draft, not
  the server text.
* **Not offline**: connect, open another project, add, rename, move, delete, find and sync. Those
  buttons are disabled while the last request failed, and enabled again on the next success.

### Running it

```
cargo run --release --bin justwrite-web            # prints the address with the token
```

On a Linux server, `packaging/linux/justwrite-web.service` is a user unit for systemd; its
comment has the install lines. The binary builds there with the four windowing packages the CI
installs, because the library still carries the desktop dependencies; a `desktop` cargo feature
that drops them for this binary is a mechanical change to the sixteen `cfg` gates that already
exist for iOS, worth it only if the server is too small for a release build of the typesetter.
Behind the HTTPS of the Nextcloud's reverse proxy, with `--listen 127.0.0.1:7272`, the service
worker works and the home-screen icon opens with no connection.

On the Mac a launchd agent in `packaging/macos` keeps it running at login; the Mac must be awake
for the phone to reach it. With Tailscale on both devices the address works from anywhere; on
the home network alone it works at home.

### Tests

* The `Session` tests of `mobile.rs` already run against the local test server of `cloud.rs`.
  Add: `add_page`, `move` at the ends, `delete`, `find` through notes, the typography pass on a
  line with straight quotes and `--`, a `write` with a `base` that merges, and one that conflicts
  and makes the draft page; the pass on changed lines only (an old paragraph with straight quotes
  kept, `---` and `* * *` kept), the reply `text` equal to a `read`, a draft sent twice taken once,
  typing on after a merge, and a draft for a chapter deleted on the desktop.
* The server: `tools/web-check.sh`, a few `curl` calls through the token to the test server,
  the same round as `tools/nextcloud-phone-check.ps1`; a huge `Content-Length` dropped with the
  server still answering after, and a chunked body answered `411`.
* The page is checked by hand on the phone: the Checks below.

## Things to check

| Item | Why | If it fails |
| ---- | --- | ----------- |
| `localStorage` size | Safari gives about 5 MB. The drafts are small; the cache of every chapter opened could grow past it on a very long novel. | Keep the last 20 chapters opened, or move the cache to IndexedDB. |
| `fetch` with `keepalive` on page hide | iOS Safari gives a hidden page little time. The write is small (one chapter); the `sync` after it may not finish. | The draft stays in `localStorage` and goes at the next show; the sync runs then. Nothing is lost either way. |
| The `textarea` on iOS | Autocorrect, smart punctuation and dictation come from the keyboard, as in `UITextView`. The caret may jump when the text is replaced after a save. | The page replaces the text only when it differs and restores the selection; when the text after the caret is unchanged (a `--` before it became `—`), the caret keeps its distance from the end. |
| A long chapter in a `textarea` | Safari handles tens of thousands of characters well; a 40,000-word chapter is unusual but possible. | Nothing now; measure with the real project. |
| Two tabs of the page | Each draft has its own key, so a tab writes only the chapters it edits; the second's send merges through `base` like a desktop change. The same chapter in two tabs shares one key: the last keystroke wins on the phone. | Nothing; that is the designed path. |

## Phases

1. **The server and the free set** (about two days): `web.rs`, the token, the page with Connect,
   Projects, Chapters, Editor, Reading, saving and sync. The iOS shell's behaviour on a web page.
2. **The cheap set** (a day): `add_page`, `move`, `delete`, `find`, the typography pass, hide
   notes, previous and next chapter.
3. **Offline** (a day): the service worker, the cache, the drafts, `base` and `merge3` in
   `write`, the draft page on conflict.

Each phase ends usable on the phone.
