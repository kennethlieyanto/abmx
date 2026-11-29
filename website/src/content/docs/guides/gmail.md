---
title: Google Cloud Gmail Setup
description: The one-time Google Cloud setup, the OAuth flow (including headless servers), and what abmx asks Gmail for.
---

`abmx` uses the Gmail API rather than IMAP because label queries are the routing
contract: the server can list exactly the messages under a label, and `abmx`
never scans or classifies the rest of the mailbox.

## One-time setup

1. **Create a Google Cloud project** — <https://console.cloud.google.com/projectcreate>.
2. **Enable the Gmail API** — APIs & Services → Library → Gmail API → Enable.
3. **Configure the OAuth consent screen** (APIs & Services → OAuth consent screen):
   - User type: **External**.
   - Add your own Google account under **Test users**.

:::caution
While the app is in "Testing", refresh tokens expire after 7 days. For a
personal tool, it is recomended that you publish the app
(Publishing status → Publish app). Publishing an app that only uses
`gmail.readonly` does not require Google verification for personal use, but
the consent screen will show an "unverified app" warning. This is expected as `abmx` will need to read the email to turn it into a structured output before sending it to Actual Budget server
:::

4. **Create credentials** — APIs & Services → Credentials → Create credentials →
   OAuth client ID → **Desktop app**.

5. Point abmx at the downloaded JSON:

```bash
abmx setup
```

`abmx setup` asks for the JSON path, copies it to
`~/.config/abmx/gmail-client.json` (mode `0600`), and sets
`[fetch.gmail].credentials_file`. By hand, the config looks like this:

```toml
[fetch.gmail]
credentials_file = "gmail-client.json"
```

Non-interactively, with an existing config:

```bash
abmx auth import --file ~/Downloads/client_secret_....apps.googleusercontent.com.json
```

`abmx auth import` accepts Google's client JSON as well as an `abmx auth
export` bundle. It copies the client to `<config dir>/gmail-client.json`
(mode `0600`), sets `[fetch.gmail].credentials_file`, and prints the next step:
`abmx auth login`. Pass `--force` to replace an existing client file or a
`credentials_file` that points somewhere else.

## Authorize

```bash
abmx auth login
```

This starts a loopback listener on `127.0.0.1:<random port>`, prints an
authorization URL, and tries to open a browser. When no browser can be opened —
a headless box, a container, `$DISPLAY`/`$WAYLAND_DISPLAY` unset, or `xdg-open`
failing — it says so and switches to the manual paste flow on its own. Approve
read-only Gmail access; the refresh token is written to
`~/.local/state/abmx/gmail-credentials.json` with mode `0600`.

Flags: `--no-browser` prints the URL only, `--port N` pins the loopback port,
`--manual` forces the paste flow.

### Headless server (or a browser on another machine)

`abmx auth login` listens on `127.0.0.1` **on the machine running it**. If you
approve in a browser on a different machine, the redirect goes to _that_
machine's localhost, where nothing is listening — you get "This site can't be
reached" even though authorization succeeded.

Without a browser abmx detects that and uses the manual flow automatically. You
can also force it with `--manual`:

```bash
abmx auth login --manual
```

1. It prints the authorization URL. Open it in any browser, on any machine.
2. The browser lands on `http://127.0.0.1:<port>/callback?code=…&state=…` and
   fails to load. That is expected.
3. Copy the **whole address** from the address bar and paste it into the
   terminal.
4. `abmx` checks `state` and exchanges the code using the PKCE verifier it
   still holds in memory.

Pasting just the `code=…` value also works; PKCE still binds the exchange to
this request, but the `state` check is skipped.

#### Alternative: forward the port over SSH

If you prefer the automatic flow, forward the loopback port from the browser's
machine:

```bash
# on the server
abmx auth login --port 43323 --no-browser

# on the browser's machine
ssh -N -L 43323:127.0.0.1:43323 you@server
```

Then open the printed URL. `--port` matters: the default is a random ephemeral
port, so the tunnel would not match.

#### Alternative: authorize elsewhere, copy the token

Run the flow on a machine that has a browser and `abmx`, then copy the
credential file. The `client_id` must be the same on both sides:

```bash
scp ~/.local/state/abmx/gmail-credentials.json server:~/.local/state/abmx/
ssh server 'chmod 600 ~/.local/state/abmx/gmail-credentials.json'
```

The file contains a client id and a refresh token — no mail, no password.

### Portable bundle (`abmx auth export`)

Copying the token file works, but it does not carry the OAuth client secret, so
the target still needs `ABMX_GMAIL_CLIENT_SECRET` or a client JSON. Export
writes one self-contained bundle instead:

```bash
abmx auth export --out abmx-gmail-auth.json
```

The bundle contains the client id, client secret, refresh token, and scopes, and
is written with mode `0600`. Install it on a server with no browser:

```bash
abmx auth import --file abmx-gmail-auth.json
```

`auth import` writes it to the configured token path (default
`~/.local/state/abmx/gmail-credentials.json`). It tells the two shapes apart by
content: a file with a `refresh_token` is installed as the token bundle, while a
Google client JSON without one is installed as the client and left for
`abmx auth login`. Alternatively mount the bundle in a container and point
`[fetch.gmail].token` at it:

```toml
[fetch.gmail]
token = "/run/secrets/abmx/gmail-credentials.json"
```

When the configured client id/secret are absent, `abmx` falls back to the bundle,
so a container needs only that one file. Use `--stdout` (or `--out -`) to pipe
the JSON, and `--force` to overwrite an existing file. The bundle is a
password-equivalent secret: anyone holding it can read the mailbox until
`abmx auth logout` revokes the refresh token.
