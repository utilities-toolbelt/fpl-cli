# fpl-cli

Manage your **Florida Power & Light** account from the command line: check your
balance, view and download bills, inspect energy usage, make a payment, and
watch outages — from a terminal, with stable exit codes and text output a person
*or* an agent can parse.

FPL publishes no official public API. This is a polite client over the same
`www.fpl.com` JSON services that FPL's own website and mobile app call. It
follows a small set of ergonomics: a fixed **verb** command surface,
**keychain** runtime secrets with stdin/env ingress, one **profile** per login, **text-first** output,
and a stable exit-code contract. Endpoint mapping is in
[`docs/api.md`](docs/api.md).

> **Status: work in progress.** The public **outage** feed needs no login and is
> fully verified. Authenticated commands target real, confirmed-reachable
> endpoints, but FPL's response *shapes* vary by account type and aren't all
> pinned down yet — reads render a best-effort flattened view of whatever comes
> back. For the raw payload (and to help map a shape), use `fpl api`.

## Install

```sh
make install          # cargo install --path . --locked → the `fpl` binary on your PATH
# or
cargo build --release # binary at ./target/release/fpl
```

The crate/repo is `fpl-cli`; the binary is **`fpl`**. Requires a recent stable
Rust toolchain. macOS, Windows, and Linux are supported (each uses its native
secret store).

## Getting started

Each FPL login is a profile, and every command that reads an account names one with
`--profile <NAME>`. There is no default, also with one profile. The password is read
from stdin or an env var, never a flag, and kept in the OS keychain, or in a vault
encrypted under a key held there.

```sh
$ fpl profiles add home
# Interactive first-time setup (prompts, no echo):
$ fpl auth login --profile home --username you@example.com
FPL password for you@example.com: ********
signed in as you@example.com; active account 1234567890

# Or fully scriptable (headless / CI / 1Password):
$ op read 'op://Private/FPL/password' | fpl auth login --profile home --username you@example.com --password-stdin

# What's configured? (never prints the password)
$ fpl auth status --profile home
```

`fpl init` is another name for `fpl auth login`. A new password is stored with the try
it gets: one FPL refuses is on record, and no command sends it again.

### When the password is sent

FPL keeps no session between commands, so each command that reads an account signs in
once with the stored password. After a try that did not sign in, later commands send
nothing and are exit 3:

| `error.reason` | What to do |
|---|---|
| `password_refused` | store the password you use at fpl.com: `fpl auth login --overwrite --profile <NAME>` |
| `account_locked` | unlock the account at fpl.com, then `fpl auth retry --profile <NAME>` |
| `account_mismatch` | the profile's `username` was changed: store that username's password |
| `password_outcome_unknown` | the password may have reached FPL and its answer was lost: the next command sends it once more after about 15 minutes, or `fpl auth retry --profile <NAME>` now |

`fpl auth retry --profile <NAME>` sends the password once more after you confirm it
(`--force` without a terminal). After a server error or no connection, where nothing
reached FPL, the next command tries again at once; a lost answer is not tried again at
once. So this makes a locked account less likely and does not rule it out. With
`--json`, `auth status` has `password_block` while a try holds the password back, and
`mismatch` while the stored password is of another username.

`fpl auth logout --profile <NAME>` removes the stored password; nothing is sent to FPL.
`fpl auth key --profile <NAME>` reads the keychain items the profile needs, so that a
new build's dialogs are answered at the screen; without a terminal a keychain read ends
after 60 seconds with exit 3 (`key_not_read`). Do not run the command again at once.

### Upgrading from a release before 0.6.0

```sh
$ fpl profiles adopt home       # once: the password and the username you have become `home`
$ fpl auth key --profile home   # at the screen: answer each dialog with Always Allow
```

Then pass `--profile home` everywhere. The password stays in its keychain item, named
by its username, and the username and active account stay in `config.json`.
`$FPL_USERNAME` and `$FPL_ACCOUNT` are no longer read by the commands, and `--username`
is a flag of `auth login` alone. The profile's username cannot change: another login is
another profile. `auth logout --forget` no longer clears the username and account from the
config; `fpl profiles remove <NAME>` takes a profile's settings with it.

**Going back**: install the earlier release. It finds the password and the config. Put
`~/.config/fpl-cli/config.json.before-storage-names`, the config as it was before the
first `profiles` command, in the place of `config.json`, since the earlier release
drops the profiles when it writes the config; keep a copy of the current one first.
If this release recorded that the password was refused and the earlier one stored
another meanwhile, commands stay stopped after the next upgrade until
`fpl auth retry --profile <NAME>` or `fpl auth login --overwrite --profile <NAME>`.

## Commands

The surface is resource groups + fixed verbs (`list`, `get`, `use`, `create`).
Most commands take an optional `[account-id]`; omit it to use the active account
(set with `accounts use`, or the first account on your login). Every command
below takes `--profile <NAME>`; the examples leave it out.

### At a glance

```sh
$ fpl summary
Account 4265842247  ·  RESIDENTIAL  ·  Jupiter
Balance         $0.00
Cycle           2026-06-26 → 2026-07-28   (day 15 of 32)
Projected bill  $204.43   ·  bill-to-date $90.94   ·  ~$6.06/day
Projected use   1389 kWh  ·  651 kWh so far        ·  ~43 kWh/day
```

`fpl summary [account-id]` is the daily-driver dashboard — balance, bill cycle,
and projected bill/usage in one call. `--json` emits the canonical
`utility-summary/v1` card (see [Output & scripting](#output--scripting)).

### Accounts & profile

```sh
fpl accounts list                 # all accounts with status, balance, and address
fpl accounts get [account-id]     # service address, meter, bill cycle, programs
fpl accounts use <account-id>     # set the active account for later commands
fpl accounts balance [account-id] # current balance and due date
fpl profile [account-id]          # account holder: name, email, phone, mailing address
```

### Config

```sh
fpl config show                   # effective non-secret settings
fpl config set account 1234567890 # keys: username, account
fpl config unset account
fpl config path                   # where the config file lives
```

`config set|unset` changes the settings of `--profile`. The config file holds only
non-secret preferences.

### Bills

```sh
fpl bills get [account-id]        # this period: projected bill, bill-to-date, daily avg
fpl bills projected [account-id]  # projected end-of-cycle bill
fpl bills list [account-id]       # prior bills (--limit/--since/--until to narrow)
fpl bills budget [account-id]     # Budget Billing plan status + monthly graph
fpl bills download [account-id]   # save a bill statement PDF (latest, or --date)
```

`fpl bills download` fetches a bill statement as a PDF. It defaults to the most
recent bill; pass `--date YYYY-MM-DD` (a date from `bills list`) for an older
one. The PDF is written to `./fpl-bill-<account>-<date>.pdf` by default, or use
`-o <path>` (`-o -` streams it to stdout, e.g. `fpl bills download -o - | open -f -a Preview`).

### Payments

```sh
fpl payments list [account-id]    # payments from the ledger (--limit/--since/--until)
fpl payments methods [account-id] # saved payment methods / options (bank on file)
fpl payments create --amount 123.45              # make a payment (asks to confirm)
fpl payments create --amount 123.45 --date 2026-08-01 --force
```

A payment draws from the bank account on file (see `payments methods`); the
date defaults to today. `payments create` **will not submit without
confirmation** — it prompts `[y/N]`, or requires `--force` in a non-interactive
shell. Money movement is hard to reverse, so `--force` is the explicit go-ahead.

**On success reporting:** FPL's payment endpoint commits the payment and *then*
sometimes returns an HTTP error (a post-commit confirmation step), so the HTTP
status is not a reliable signal — a 400 does **not** mean the charge didn't
happen. `create` therefore reads your account balance before and after
submitting and reports success from the balance change, not the response. If the
balance drops by the amount, it reports the payment as posted (even if FPL
returned an error); if it doesn't, it reports the payment did not post. FPL also
rejects a second payment for the same amount on the same day.

### Usage

```sh
fpl usage get [account-id]                 # current-period kWh, projected cost, daily avg
fpl usage hourly [account-id] --date 07-04-2026   # hourly kWh (default: yesterday)
fpl usage appliances [account-id]          # appliance-level (disaggregated) breakdown
```

### History

```sh
fpl history list [account-id]                 # account ledger (default --type account)
fpl history list [account-id] --type deposit  # deposit history
fpl history list --since 2026-01-01 --limit 5 # range flags work on any ledger
fpl history types                             # valid --type values
```

### Meter & alerts

```sh
fpl meter [account-id]    # smart-meter (AMI) status: reporting, breaker state, ping window
fpl alerts [account-id]   # account alert/banner state (balance alerts, collection thresholds)
```

### Reference data (no login required for the data itself)

```sh
fpl lookup cities   # Florida cities in FPL's service territory
fpl lookup zips     # Florida ZIP codes in FPL's service territory
```

### Outages (no login required)

```sh
$ fpl outages list --name broward
COUNTY | OUT | SERVED
Broward | 70 | 853,654
TOTAL OUT | 70

fpl outages list                  # all counties FPL serves
```

### Raw API escape hatch

Anything not yet wrapped in a subcommand — or the raw JSON of one — with your
session:

```sh
fpl api GET /cs/customer/v1/resources/header
fpl api POST /cs/customer/v1/accountservices/resources/loginNew?mediaChannel=IOS --data '{}'
```

Paths are relative to `https://www.fpl.com`, or pass a full `https://` URL
(`http://` only to this machine). Output is always JSON.

### Use with Claude

`fpl mcp` serves four read-only tools to Claude over MCP: `fpl_balance`,
`fpl_bills`, `fpl_payments` and `fpl_usage`. Nothing can make a payment or change
your account. Payments come from FPL's 25 most recent ledger entries, the same
window as `fpl payments list`.

**Claude Code.** After `fpl auth login --profile home`:

```sh
claude mcp add fpl -- fpl mcp --profile home
```

Or install the `fpl-cli` plugin from
[claude-plugins](https://github.com/piekstra/claude-plugins), which runs the same
command.

**Claude Desktop.** Download `fpl-<version>.mcpb` from the
[latest release](https://github.com/utilities-toolbelt/fpl-cli/releases/latest) and open it.
It asks for an fpl profile, or your FPL username and password, which Claude Desktop
keeps in its secure store. With the profile filled, it reads that profile's stored
password (`fpl auth login --profile <NAME>` first). Left empty, it passes the username
and password to the bundled `fpl` as `$FPL_USERNAME` and `$FPL_PASSWORD`, which it uses
only while no fpl profile exists on the computer. Then `fpl info` has the field
`mcp_environment_login`, the username it acts for; it is absent otherwise.

In that mode a password FPL refuses is not sent again, also after Claude Desktop
restarts the extension: what came of its last try is kept in fpl's vault (`piekstra.fpl`
/ `vault-key`, so the first tool call can raise a keychain dialog for the extension's
`fpl`), with the username and a keyed hash of the password, never the password. A
different username or password starts afresh, and the same four reasons stop a tool call,
`password_outcome_unknown` with its one more try after about 15 minutes. `fpl auth status`
shows the record (`method: "environment"`). `fpl auth retry` sends nothing: it clears the
record after asking (`cleared: true`), so the next tool call sends the password once more.
A record that does not read stops the tool calls as well, until `fpl auth retry` removes
it. The first `fpl profiles add` or `adopt` removes a record that holds no refusal, since it
is unused from then on. One that holds a refusal stays, so removing that profile again does
not let the refused password go out: `fpl auth retry`, `fpl auth reset` or new extension
credentials remove it. After a refusal,
better adopt a profile: `fpl profiles adopt home`, then put `home` in the extension's
profile field.

Any other MCP client that launches a local server can run `fpl mcp`.

**Claude on the web and mobile.** claude.ai reaches tools through a remote
connector, and your FPL password stays on your computer, so `fpl` serves the same
tools from your computer to a connector you deploy into your own Cloudflare
account:

```console
$ fpl mcp --new-token            # once: a bearer token, saved in the keychain and printed for the Worker
$ fpl mcp --http --port 8740     # serve on 127.0.0.1 only
```

The connector, [cli-common's `connector/`](https://github.com/piekstra/cli-common/tree/main/connector#tools-from-your-computer-home-modules),
reaches that port through a Cloudflare Tunnel in your account; its README walks
through the tunnel, the VPC service, a launchd agent that keeps the server running,
and the `HOME_FPL_TOKEN` secret, with the threat model. `--http` binds 127.0.0.1
only, refuses to start without the token, refuses any request whose `Host` is not
loopback or that carries an `Origin`, and serves the read-only tools only. The
password never leaves your computer, but tool results do: your balance, bills,
payments and usage pass through Cloudflare and reach Claude
([`SECURITY.md`](SECURITY.md)). While the computer sleeps, the tools answer that it
is offline.

After `fpl self-update`, restart the server: a running one keeps the old code, and
its launchd agent restarts it only when it exits. Its start line names the version.

```console
$ launchctl kickstart -k gui/$(id -u)/com.piekstra.fpl-mcp-http
```

`self-update` does not reach a Claude Desktop extension, which runs its own copy.
Install the new release's `.mcpb` too.

### Updating

```sh
fpl self-update --check    # is a newer release available?
fpl self-update            # download the latest release for your platform and replace the binary
```

`fpl self-update` pulls the matching `fpl-<target>.tar.gz` from this repo's
GitHub Releases and swaps the running binary in place. (`fpl update` still works
as an alias. If you installed with `cargo install`, `git pull && make install`
also works.)

### Shell completions & discovery

```sh
fpl completions zsh > ~/.zfunc/_fpl   # bash | zsh | fish | powershell | elvish
fpl info                             # machine-readable capabilities (cli-info/v1 JSON)
```

`fpl info` reports the command surface, auth method, and version as JSON — handy
for agents and tooling that introspect the CLI before driving it.

## Output & scripting

**Text is the default.** Resource reads render `Key: value` blocks and
pipe-delimited tables (`ALL_CAPS` headers) — token-dense and parseable without
JSON. `--json` switches the profile commands to the shared **utility/v1** DTOs
from [cli-common](https://github.com/piekstra/cli-common): `summary` and
`accounts balance` emit a `utility-summary/v1` card, and `bills list`,
`payments list`, and `history list` emit `<record>-list/v1` envelopes with the
rows under `items` (narrow them with `--limit`/`--since`/`--until`). Elsewhere
`--json` is the raw FPL payload or a control-plane DTO (`auth status`, `info`,
and `fpl api`, which is always JSON). For the raw structure of a resource
read, pipe it through `fpl api`.

Data goes to stdout; diagnostics and confirmations go to stderr.

```sh
# Total customers out across all FPL counties:
fpl api GET https://www.fplmaps.com/customer/outage/CountyOutages.json \
  | jq '[.outages[] | (.["Customers Out"] | gsub(",";"") | tonumber)] | add'
```

### Global flags

| Flag | Meaning |
|------|---------|
| `-a, --account <number>` | Account to act on (else the profile's active account → first account) |
| `--profile <NAME>` | The login: required on every command that reads an account |
| `-v, --verbose` | Extra diagnostics on stderr (never secrets) |
| `-q, --quiet` | Suppress non-error stderr output |

### Environment variables

| Var | Purpose |
|-----|---------|
| `FPL_USERNAME`, `FPL_PASSWORD` | `fpl mcp` without `--profile` only, while no profile exists: the Claude Desktop extension's login |
| `FPL_MCP_TOKEN` | `fpl mcp --http` only: the bearer token, read before the keychain |

Every other command reads the profile's stored password — pass a new one to
`auth login`/`set-credential` via `--password-from-env` / `--from-env`.

### Exit codes

| Code | Meaning |
|------|---------|
| `0` | Success |
| `1` | Unexpected / keychain error |
| `2` | Usage error (bad input, a missing `--profile`, unconfirmed payment) |
| `3` | Authentication required or rejected, or a keychain dialog not answered (`key_not_read`) |
| `4` | Not found (unknown account, empty result) |
| `5` | Network / upstream error |

## Regional support

Works for standard FPL (**"main region"**) accounts. Former **Gulf Power**
accounts in Northwest Florida use a different AWS Cognito login flow and aren't
supported yet — contributions welcome.

## Disclaimer

Unofficial and not affiliated with, endorsed by, or supported by Florida Power &
Light. It uses undocumented endpoints that can change or break at any time. Use
it with your own account, at personal scale, and within FPL's Terms of Service.
No warranty — see the license.

## License

Copyright (C) 2026 Caleb Piekstra. Licensed under the GNU Affero General Public
License, version 3 only (AGPL-3.0-only); see [LICENSE](LICENSE). Releases up to
and including v0.5.3 were published under MIT OR Apache-2.0.
