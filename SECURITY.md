# Security policy

## Reporting a vulnerability

Please report security issues **privately** — do not open a public issue.

- Preferred: open a [GitHub private security advisory](https://docs.github.com/en/code-security/security-advisories)
  on this repo ("Security" tab → "Report a vulnerability").
- Or contact the maintainer (see `.github/CODEOWNERS`).

We aim to acknowledge within a few days and coordinate a fix/disclosure with you.

## How this tool handles your credentials

`fpl-cli` authenticates to your real FPL account, so credential handling is the
core security concern:

- **Password storage.** Each profile's FPL password is in an owner-only file under
  `~/.config/fpl/vault/`, encrypted with the key in the OS-native secret store (macOS
  Keychain, Windows Credential Manager, or Linux Secret Service) under `piekstra.fpl` /
  `vault-key`, beside the record of its last try. The profile that adopted the password
  of a release before 0.6.0 keeps it in the item it was in, `piekstra.fpl` named by its
  username (one under the older `fpl-cli` service moves there on first read). `fpl mcp`
  without `--profile`, while no profile exists, uses `$FPL_PASSWORD`
  ([The MCP server](#the-mcp-server)). It is never written to a config file, log, or the
  command line.
- **A refused password is not sent again.** What came of each try is kept beside the
  password, so a password FPL refused, or an account it locked, stops every later command
  until a person stores another password or confirms one more try (`fpl auth retry`).
- **Ingress.** Getting the password into the store (keychain item or vault) is a
  setup-time step: `fpl auth login` (also `fpl init`) / `fpl set-credential` read it
  from stdin (`--stdin` /
  `--password-stdin`) or a named env var (`--from-env` / `--password-from-env`).
  There is deliberately **no `--password=<value>` flag** — flag values leak into
  `ps`, shell history, and pasted transcripts.
- **In memory.** Secrets are wrapped in a `Secret` type that redacts itself in
  `Debug`/`Display` output and is zeroized on drop. It is read only at the point
  of use.
- **On disk.** `~/.config/fpl-cli/config.json` holds only non-secret preferences
  (each profile's username and active account number), and so does the copy
  `config.json.before-storage-names` beside it, made by the first `profiles` command. No password, token, or cookie is
  persisted there.
- **Over the network.** All requests go to `https://www.fpl.com` (and the public
  `fplmaps.com` outage feed) over TLS. The session JWT and cookies from login
  live in memory for the duration of a single command and are not saved.

On Windows, whose Credential Manager holds 2,560 bytes per credential, a longer value is stored across several credentials with the suffix `.pk-split-` and read back whole. After a downgrade, run `fpl auth logout --profile <NAME>` from a current build: an older build's logout leaves the parts, and its `--forget` clears the name they are found by.

## The MCP server

`fpl mcp` serves read-only tools to an MCP client (Claude Code, Claude Desktop) over
stdio; the server opens no port unless run with `--http` (below). **What the tools
return goes to Claude on every path**, as part of your conversation: your balance,
due date, bills, payments, electricity use, service address and, where a tool lists
accounts or the detailed format is asked for, the account number.

With `--profile <NAME>` it signs in with that profile's stored password, as every command
does, keeps the session in memory while it runs, and keeps what came of each try beside
the password: a refused one is not sent again, by this server or any command. A tool
never prompts; a missing or refused password is an error asking the user to run
`fpl auth login --profile <NAME>` in a terminal.

Without `--profile`, and only while no profile exists, it uses `$FPL_USERNAME` and
`$FPL_PASSWORD`. Its first answer, and `fpl info`, name that login. What came of the
password's last try is kept in the vault entry `environment-login`: the username, an
HMAC-SHA256 of the password under a random key kept in the same entry, and the record,
all encrypted under the vault's key; never the password or a plain hash of it. So a
password FPL refused is not sent again, also after Claude Desktop restarts the server,
until the username or password changes or `fpl auth retry` clears the record. Keeping
that record reads the vault's key, so the first tool call can raise a keychain dialog
for the extension's `fpl`. A record that does not read stops the tool calls too, until
`fpl auth retry` removes it after asking. The first `fpl profiles add` or `adopt` deletes
an entry that holds no refusal, which is unused from then on. One that holds a refusal
stays, so removing that profile again does not re-arm the refused password, until `fpl auth
retry`, `fpl auth reset` or new extension credentials remove it. With any profile there, `fpl mcp` without `--profile` is exit 2
and lists them.

The Claude Desktop extension (`.mcpb`) has a profile field, and holds the username and
password in Claude Desktop's secure store (`user_config`, the password `sensitive`). It
passes `--profile` with the field, empty when it is, and the username and password as
`$FPL_USERNAME` and `$FPL_PASSWORD`.

`fpl mcp --http --port <PORT>` serves the same tools over HTTP for the user's own
Cloudflare Worker, which reaches it through the user's own Cloudflare Tunnel
(cli-common's `connector/`). It binds 127.0.0.1 only, with no flag for another
address, and refuses to start without a bearer token of 32 or more characters, from
`FPL_MCP_TOKEN` or the keychain item `mcp-http-token` (`piekstra.fpl`), which `fpl
mcp --new-token` makes from 256 random bits and replaces only with `--overwrite`.
**A copy of the token lives in your Cloudflare Worker**, as its `HOME_FPL_TOKEN`
secret. Every request must carry the token (compared in constant time) and a `Host`
of `127.0.0.1` or `localhost`, and must not carry an `Origin`; there are no CORS
headers. Only the read-only tools are served (all four are). The password stays on
your computer: the Worker sends tool calls and receives results, and never sees the
password or an FPL session.

**Tool results also cross Cloudflare on this path**, through your tunnel and your
Worker, on their way to Claude. Who holds what, and what a leaked token can do, is in the connector's
[threat model](https://github.com/piekstra/cli-common/blob/main/connector/README.md#threat-model).

`fpl auth logout --profile <NAME>` removes the password and does not touch `mcp-http-token` or stop `fpl
mcp --http`. `fpl auth logout --forget` removes the token from the keychain too, and
says so, but a running server keeps the token it started with. To revoke the connector's access, run `fpl mcp --new-token
--overwrite` and restart the server (`launchctl kickstart -k gui/$(id -u)/com.piekstra.fpl-mcp-http`);
the old token works until the restart. To stop serving, run `launchctl bootout
gui/$(id -u)/com.piekstra.fpl-mcp-http` and stop the tunnel.
A token supplied through `$FPL_MCP_TOKEN` is not stored, so the logout cannot reach it: to end it, unset the variable and stop the server.

## No personal data in the repo

This repository must never contain a real account number, service address,
email, cookie, or credential — in code, tests, fixtures, or commits. Use the
placeholder account number `1234567890`. CI runs `gitleaks` to help enforce this.

## Payments

`fpl payments create` moves real money. It refuses to submit without an
interactive `[y/N]` confirmation or an explicit `--force`, and never stores
payment instrument details.

## Dependencies

CI runs `cargo audit` and `cargo deny` on every push and pull request.

## Supported versions

Pre-1.0: only the latest release receives fixes.
