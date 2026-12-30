# Changelog

## v0.6.2 — unreleased

- Built on cli-common v0.60.0: `self-update` re-signs with the Apple Development identity when
  the keychain has one, else `pk-cli-codesign`, and keeps the code identifier `fpl`. It used to
  put every update back on `pk-cli-codesign`, so each update raised the keychain dialog again.

## v0.6.1 — 2026-12-14

- The Claude Desktop extension's record of a refused `$FPL_PASSWORD` stays when the first profile
  is added. Before, `profiles add` deleted it, and removing that profile again let the next tool
  call send the refused password. A record that holds no refusal is still removed, as before.
  `auth retry`, `auth reset` or other credentials in the extension remove one that does.


## v0.6.0 — 2026-12-13

**Breaking**

- **Every command that reads an account needs `--profile <NAME>`**; `info`, `outages`,
  `profiles`, `config path|show`, `completions` and `self-update` do not. There is no
  default, also with one profile. Without it a command is exit 2, reason
  `profile_required`, and lists the names.
- **Run `fpl profiles adopt <NAME>` once**, then `fpl auth key --profile <NAME>` at the
  screen. See "Upgrading" in the README, the way back included.
- `$FPL_USERNAME` and `$FPL_ACCOUNT` are no longer read by the commands, and `--username`
  is a flag of `auth login` alone. The profile's settings hold both.
- `auth logout` sends nothing to FPL, and removes the profile's password; `--forget` also
  removes the `mcp --http` token. **`--forget` no longer clears the username and account
  from the config**, which holds the profiles: `profiles remove <NAME>` takes a profile's
  settings with it.
- `fpl mcp` takes `--profile`. Without it, and only while no profile exists, it uses
  `$FPL_USERNAME`/`$FPL_PASSWORD`, the Claude Desktop extension's. What came of that
  password's last try is kept in the vault, so a refused one is not sent again after a
  restart either; `auth status` and `auth retry` without `--profile` show and clear it.
- `config show` prints the whole config, every profile's settings included;
  `config show --profile <NAME>` prints that profile's username and active account.
- `fpl info` has `mcp_environment_login` while `fpl mcp` would use the extension's login.

**The stored password**

- **A password FPL refused, or an account it locked, is not sent again** by any command
  until a person acts: `auth login --overwrite` with another password, or `auth retry`.
  Up to now every command sent it again. `auth status` has `password_block`.
- `auth login` and `init` store a new password with the try it gets, so a refused one is
  on record.
- A changed `username` of a profile stops its commands, so a password does not go out
  under another name.

**New**

- Several logins side by side: `fpl profiles add|list|rename|remove|leftovers`.
- `auth retry`, `auth key`, `auth reset`.
- The Claude Desktop extension has a field for an fpl profile.
- A keychain read without a terminal ends after 60 seconds with exit 3 (`key_not_read`).
- cli-common v0.57.0, up from v0.29.0.

## v0.5.3 — 2026-11-04

- `auth logout --forget` speaks to a server on `$FPL_MCP_TOKEN` too, which never had a keychain item to remove.
- cli-common v0.29.0, up from v0.27.0.

## v0.5.2 — 2026-11-03

- `auth logout --forget` removes the connector token `mcp-http-token`, and says what that does
  not end: a running `fpl mcp --http` keeps the token it started with. Every step of a forget is
  attempted, and every failure reported.
- The connector example moves to port 8740. `rhd` documents 8732, so the two could not run side
  by side. Nobody has deployed; a port you already chose keeps working.
- On Windows, a session too long for one credential is split and read back as one.
- cli-common v0.27.0, up from v0.24.0.

## v0.5.1 — 2026-11-03

- `fpl api` refuses a plain `http://` URL, except to this machine (exit 2). It sent the
  session JWT and cookies in the clear. An `https` URL to any host still works, since you
  named it.
- A redirect that leaves `https`, or goes to another host while the session JWT is in
  use, is now an error rather than followed, since reqwest keeps FPL's `jwttoken` header
  on every hop. `fpl outages` reads a public feed with no JWT, so only the `https` rule
  applies there.
- A network failure's message names the host, not the whole URL.
- cli-common v0.24.0, up from v0.21.0.

## v0.5.0 — 2026-11-03

- `fpl mcp`: read-only tools for Claude, the `utility/v1` set from cli-common's
  `pk-cli-utility`: `fpl_balance`, `fpl_bills`, `fpl_payments` and `fpl_usage`. They
  run over stdio for Claude Code and Claude Desktop, and with `--http` on 127.0.0.1
  behind a bearer token for Claude on the web and mobile through your own Cloudflare
  Worker and tunnel.
- Releases attach `fpl-<version>.mcpb`, a Claude Desktop extension, and a Windows
  x86_64 tarball.
- `fpl mcp` reads `$FPL_PASSWORD` before the keychain, so an extension can pass the
  password from its settings. Every other command still reads only the keychain.
- `fpl mcp` reads the config on each call, not at start.
- `self-update` says to restart a running `fpl mcp --http` and to install the new
  `.mcpb`.
- Sign-in: only a 401 from FPL's login is now exit 3. Any other failing status (a 5xx,
  a 429, a 403 from FPL's edge) is exit 5, since it says nothing about the credentials.
- cli-common v0.21.0, up from v0.5.0. Rust 1.89 or later.
