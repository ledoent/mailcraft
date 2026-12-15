# MailCraft — ledo reviewed rebuild

This fork (`ledoent/mailcraft`) exists to run MailCraft only from builds we reviewed and compiled
ourselves. Upstream is [UCSLabs/mailcraft](https://github.com/UCSLabs/mailcraft), a community app
listed in storytold's Craft launcher; it is not a storytold project.

- `main` mirrors upstream. Our work lives on `ledo/<upstream-tag>` branches, which
  `ledo/assemble.sh` builds from `ledo/repos.yaml`. Each one holds the reviewed upstream tag, then
  the upstream pull requests still in flight (only their own commits), then a `LEDO-PICKS:`
  marker commit naming them, then ledo's own commits.
- We never install upstream's binaries, and our builds never fetch or install anything themselves.

## What the ledo commits change

| Change | Where |
|---|---|
| No update check: `update::latest()` returns an error; the app gets `update_check: None` | `crates/net/src/update.rs`, `apps/mailcraft/src/main.rs` |
| No update download or self-install: `update_download::download()` errors, `HostUpdates::of_this_copy()` is `None`, `update_download: None` | `crates/net/src/update_download.rs`, `apps/mailcraft/src/main.rs` |
| No first-run "check for updates?" bar (`development_build: true`) | `apps/mailcraft/src/main.rs` |
| `--finish-update` installer hand-off disabled | `apps/mailcraft/src/main.rs` |
| No problem-report relay to mailcraft.work: `report::relay()` is `None`, `MAILCRAFT_REPORT_URL = ""` | `crates/net/src/report.rs`, `.cargo/config.toml` |
| The default Microsoft registration is "MailCraft (ledo)" (`feff5aa1…`, ledoweb.com directory, assignment required, public client, redirect `http://localhost`). A saved application ID in Options overrides this default. | `.cargo/config.toml` |
| For meas-inst.com and duropc.com, Add Account selects Microsoft 365 and "MailCraft (MEAS)" (`6eef1698…`, Measurement Instruments, single tenant, assignment required, redirect `http://localhost`). The account keeps the client ID and tenant used at sign-in. Existing accounts are unchanged. | `.cargo/config.toml`, `crates/ui-egui/src/account_setup.rs` |
| Add to Calendar, on an invitation still waiting for the Microsoft 365 calendar to sync, saves it on this computer without replying. The unchanged copy gives way when the account's meeting arrives, including one that Exchange returns under its own ID (UCSLabs/mailcraft#2807). Local only: not offered upstream | `crates/engine/src/cmd/calendar/invitation.rs`, `crates/engine/src/cmd/remote.rs`, `crates/ui-egui/src/reading/invitation.rs` |
| A whole domain can be taken off the recipient suggestions, on top of #2841: `compose.hideSuggestion {"email": "@example.org"}`. `compose.showSuggestion` with one address keeps that person on. The organisation's people (#2886) follow the same list. No button for a domain, only the command | `crates/model/src/mailbox.rs`, `crates/engine/src/cmd/compose.rs`, `crates/ui-egui/src/compose.rs` |
| Upstream pull requests still in flight: `picks` in `ledo/repos.yaml`. Each build's `LEDO-PICKS:` commit names the ones it took and at which commit. Drop an entry once a release has it | `ledo/repos.yaml` |

`ledo/build.sh` refuses a build whose binary still contains `api.github.com` or
`mailcraft.work/api`.

## Build

```sh
ledo/build.sh                  # arm64; ARCH=universal for Intel too
open target/macos-package/MailCraft.app
```

The script uses upstream CI's pinned Rust (read from `package.yml`). It downloads crates first,
then builds with Cargo offline. Signing defaults to ad hoc. For a consistent Keychain identity
across rebuilds, choose a Developer ID Application identity from
`security find-identity -v -p codesigning`. Set its uppercase fingerprint once per checkout:

```sh
git config --local mailcraft.appSigningIdentity 'REPLACE_WITH_40_HEX_DIGITS'
```

With that setting, the script checks the identity before building, then signs and verifies
`target/macos-package/MailCraft.app` after the binary checks. Signing contacts Apple's timestamp
service. Install that app directly. The DMG and CLI retain ad-hoc signatures. Nothing is notarized.
If the configured identity is unavailable, the build stops. Update the fingerprint on renewal or
run `git config --local --unset mailcraft.appSigningIdentity` to return to ad-hoc signing.

## Taking a new upstream release

```sh
ledo/review-upgrade.sh v0.16.0 v0.17.0 | tee review-v0.17.0.txt
```

The script builds and runs nothing. It prints:

- the tag and commit signatures;
- diffs of the paths that decide what the app sends, runs, trusts or replaces;
- dependency changes, and any dependency not from crates.io;
- network hosts that are new in production code;
- new process spawns, environment reads and `unsafe`;
- new call sites of anything we patch out;
- cargo-audit, osv-scanner and cargo-deny results, with upstream's ignores dropped.

Read the flagged diffs. Then follow the `next` steps the script prints.

## Assembling a build

`ledo/repos.yaml` names the `base` tag, the `target` branch, and the in-flight upstream pull
requests (`picks`, in order). Each pick contributes only its own commits, from where its branch
leaves `upstream/main`, never the rest of upstream's branch. So an in-flight change never brings in
upstream code that hasn't been reviewed.

```sh
ledo/assemble.sh                                # base, picks, the LEDO-PICKS marker, ledo's own commits
.git/ledo-assemble/assemble.sh --continue       # after resolving a conflict and git add
.git/ledo-assemble/assemble.sh --abort
```

While it runs, the tree is at an earlier commit, which may not have the script yet. So it keeps
a copy of itself in `.git/ledo-assemble/`, and `--continue` and `--abort` run from that copy.

- ledo's own commits are those after the `LEDO-PICKS:` marker of `local_from`. By default that is
  the target itself, so a rebuild keeps them. For a new tag, set `local_from` to the branch built
  last.
- Commit ledo changes on top of the assembled branch as usual. The next assembly replays them.
- The script builds into `ledo-assemble/<target>`. It keeps an earlier target as
  `<target>-before-<time>`, and never pushes.
- It turns on `rerere`, so a conflict resolved once is replayed on the next assembly.
  A replay can carry an outdated line along: compare each pick that stopped with its PR.
- Translation catalogues that are regenerated without a conflict (`cargo xtask i18n`) are not
  replayed: run it again when the script stops at a catalogue.
- For each pull request, it reports when the PR is merged or closed, and when the ref named
  differs from the PR's head.
- A pull request that needs more than its conflicts resolved to fit the tag comes from a branch
  of its own on the tag, `ledo-bp/<pr>-<tag>`, holding it adapted (`adapted: true`). rerere
  replays only the conflicting hunks, so a fix elsewhere in the file would be lost on the next
  assembly.

## Review of v0.18.0 (2026-12-15)

Static review of upstream commit `b7136c823` (294 commits after v0.17.1), from
`ledo/review-upgrade.sh v0.17.1 v0.18.0` and a reading of the flagged diffs. Nothing malicious
found, and nothing that needs a new ledo patch. Every in-flight change still applies. All but
#2764 and #2841 now come straight from their own branches instead of v0.17.1 backports.

**What we patch out**

- The files the updater and report-relay patch touches are unchanged upstream, apart from
  unrelated lines of `main.rs`. No new call sites, no new command-line arguments.
- The agent gate, the control channel and the MCP server are unchanged upstream, and there is no
  new agent command.

**Supply chain**

- No new git dependencies; `winit` is still `UCSLabs/winit@1477b12`. Bans, licences and sources OK.
- New in-tree crate `mailcraft-keylock` (post-quantum mailbox keys, upstream #2336). Only its fuzz
  target uses it: it isn't in the app yet. Through it come `ml-dsa`, `ml-kem`, `slh-dsa` and `kem`
  (pre-1.0) from crates.io.

**Advisories**

- The known ones stand: `rsa`, `crypto-bigint`, `curve25519-dalek`, `rustix`.
- New: RUSTSEC-2025-0144 and two GHSA notices, all `ml-dsa` 0.0.4, reached only through keylock.
  Look again when keylock is wired into the app.
- `ecdsa` 0.17.0 (RUSTSEC-2026-0675, P-521 signing), already in v0.17.1: MailCraft only verifies
  with it, on P-256 and P-384.

**Network, apart from your own mail servers**

- Calendar servers (CalDAV) are now on as a read-only preview, where v0.17.1 needed
  `MAILCRAFT_DAV=1`. Nothing is asked until one is set up for an account; `MAILCRAFT_DAV=0` turns
  it off. The password goes only to the origin that challenged for it, over TLS.
- A personal Microsoft account (Outlook.com) sends through `smtp-mail.outlook.com:587` with a
  token for `SMTP.Send` alone; STARTTLS is required. Work and school accounts still send through
  Graph.
- A JMAP server that stores mail encrypted may fetch remote pictures for the reader. A failure
  leaves the placeholder; the picture is never fetched directly instead.

**Local**

- `unsafe_code = "forbid"` still holds, with no new `unsafe` and no new programs run.
- The mailbox format versions are those of v0.17.1.

**Residual risk**

- As before, the review targeted the paths above, not all 44k added lines. Not read: the
  internals of sync, EWS and JMAP, keylock's cryptography, Android, iOS and the web app.

## Review of v0.17.1 (2026-12-13)

Static review of upstream commit `6fb3439` (1,796 commits after v0.16.0), from
`ledo/review-upgrade.sh v0.16.0 v0.17.1` and a reading of the flagged diffs. Nothing malicious
found, and nothing that needs a new ledo patch.

**What we patch out**

- Every spot the updater and report-relay patch touches is unchanged upstream, and the patch
  replays as is: `crates/net/src/update.rs`, `update_download.rs`, `report.rs`, `self_update.rs`,
  `updater.rs`, `.cargo/config.toml`, and in `main.rs` `of_this_copy()`, the
  `update_check`/`development_build`/`update_download` block, `FINISH_UPDATE` and `report::relay()`.
  No new call sites of any of them, and no new command-line arguments or `Services` fields for
  updates or reports.

**Supply chain**

- No new git dependencies; `winit` is still `UCSLabs/winit@1477b12`. New in-tree crates:
  `mailcraft-print`, `mailcraft-zimbra`. New from crates.io include `resvg` (default features
  off), `pdf-writer` and `subsetter`; `jiff` goes to 1.x. Licences unchanged; cargo-deny: bans,
  licences and sources OK.
- Newly ignored upstream: RUSTSEC-2024-0370 and GHSA-wrw7-89jp-8q8g, both from `drag`'s GTK side.
  `drag` is a Windows-only dependency. The new GTK, glib and zbus advisories are on Linux and
  Windows code paths only.

**Advisories**

- The same three OpenPGP-side ones as v0.16.0 (`rsa`, `crypto-bigint`, `curve25519-dalek`).
  Signing and decryption now go through gpg-agent or the system key stores, so no private-key
  operation runs inside MailCraft. Plus the `rustix` 1.1.5 unsoundness notice, as before.

**Network, apart from your own mail servers**

- On Connect in Add Account, even when DNS SRV records found the servers, the domain's own
  autoconfig documents are now read for an OAuth issuer. Only the domain is sent. These fetches
  now allow public addresses only.
- Removing a Google account revokes its token at Google; removing a Microsoft account offers
  Microsoft's pages as links (`account.live.com`, `myapplications.microsoft.com`), opened only on
  a click.
- `sync.infomaniak.com` is a calendar preset for Infomaniak accounts. It stays off unless
  `MAILCRAFT_DAV=1`.
- Sender pictures now refuse SVG. Pictures in messages are drawn by `resvg` with no external
  loading.

**Local**

- `unsafe_code = "forbid"` still holds, and there is no new `unsafe`.
- File › Print runs `lpstat`/`lp` from `PATH`, without a shell. The printer name is checked, the
  title has control characters stripped, and the file comes after `--`.
- Attachment previews hand an attachment's bytes, in a private folder, to `pdfcraft-cli` or
  `photocraft-cli` if either is installed. v0.17.1 also looks in `/opt/homebrew/bin` and
  `/usr/local/bin` for them. Neither is installed here. Installing either means a sender's
  attachment reaches that program on preview.
- Test-only Zimbra accounts appear only with `MAILCRAFT_ZIMBRA=1`.

**Residual risk**

- As for v0.16.0, the review targeted the paths above, not all 235k changed lines. Not read: the
  internals of sync, Graph, HTTP, EWS, JMAP and Zimbra in `crates/`; Linux-only GNOME accounts;
  Android and iOS.

## Review of v0.16.0 (2026-12-05)

Static review of upstream commit `acc15a9`. Nothing malicious found.

**Supply chain**

- Every crate but one comes from crates.io. The exception is `winit`, from `UCSLabs/winit@1477b12`. That fork is upstream winit 0.30.13 plus 13 files of changes, all under `wayland/`, so none of it compiles on macOS.
- The three `build.rs` files only generate code from repo files.
- Every GitHub Action in CI is pinned by SHA.

**Advisories**

- 3 known, all in OpenPGP dependencies. Upstream's reasons for ignoring them hold for this tag: no RSA private-key operation runs inside MailCraft, `crypto-bigint` is used only for Ed448 parsing, and the dalek bug needs a nightly build.
- Unsoundness notice: `rustix` 1.1.5.

**Code**

- `unsafe_code = "forbid"` across the workspace, and no `unsafe` in its own code.
- Secrets are stored only in the macOS Keychain.
- TLS always uses the system verifier. STARTTLS can't be downgraded.
- OAuth uses PKCE and a state check.
- Nothing is run through a shell, and attachments open only on a click.

**Network, apart from your own mail servers**

- Off by default: sender pictures (Gravatar gets an unsalted SHA-256 of the address; favicon.im and Google get the domain), and remote images (sender DMARC-gated).
- On Connect only: provider lookup through DNS-over-HTTPS (Cloudflare, then Google), autoconfig, and Thunderbird's ISPDB. These send only the domain.
- Absent: telemetry, analytics and AI calls.

**Local**

- On macOS, an empty regular file at `~/Library/Application Support/MailCraft/control-agents-only.local`
  enables agent access on `127.0.0.1:7991` on normal launches. Remove the file and restart to turn it off.
  The preference skips sample runs, explicit mailbox paths and runs without preferences. An explicit
  port on a normal launch still uses agents-only mode while the file exists.
  Connect with `mailcraft-cli mcp --connect 127.0.0.1:7991`. Local processes that can read the
  session key can read mail and prepare drafts. Treat message content as untrusted data.
  MailCraft asks the owner before sending or deleting through the bridge, including a move to
  Deleted Items. This gate covers the control channel only. Without the preference, always pair
  an explicit `--control` with `--control-agents-only`.

**Residual risk**

- About 680k lines of mostly machine-written Rust: the review targeted the paths above, not every line.
- The mailbox file is not encrypted at rest. Keep FileVault on.
- Add Account uses the Measurement Instruments tenant from the first request for its configured domains. Other Microsoft addresses still start at `/common` and use the installation default. Check the application ID in Options before adding an account in another directory.
