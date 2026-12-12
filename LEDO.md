# MailCraft — ledo reviewed rebuild

This fork (`ledoent/mailcraft`) exists to run MailCraft only from builds we reviewed and compiled
ourselves. Upstream is [UCSLabs/mailcraft](https://github.com/UCSLabs/mailcraft), a community app
listed in storytold's Craft launcher; it is not a storytold project.

- `main` mirrors upstream. Our work lives on `ledo/<upstream-tag>` branches: the upstream tag plus
  a small stack of `ledo:` commits, replayed onto each new tag.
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
