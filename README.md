# kakaotalk-web

Connect KakaoTalk to an AI agent.

`kakaotalk-web` runs a KakaoTalk session on a server and exposes it as a web app that a browser agent
(or any HTTP client) can drive. The agent signs in once; the server keeps the session, so it never has
to log in again.

It is an **unofficial** client built on the reverse-engineered LOCO protocol. See [Risks](#risks).

## How it works

```
agent (browser or HTTP)  ──HTTPS──▶  kakaotalk-web gateway  ──LOCO──▶  KakaoTalk
                                      (keeps the session)
```

- **Gateway** (`backend/bin/web`, Rust/axum): holds the KakaoTalk login and LOCO connection, serves the web app,
  and exposes a small JSON API for agents.
- **Web app** (`frontend`, Solid.js): the chat UI, with stable element hooks so an agent can operate it reliably.
- Access requires a secret **access key**. Agent slots additionally require an **agent token**.

## Run

Docker (HTTPS must be terminated in front of it; cookies are `Secure`):

```sh
# .env
KAKAOTALK_WEB_ACCESS_KEY=<16+ chars, e.g. openssl rand -hex 16>
KAKAOTALK_WEB_AGENT_TOKEN=<24+ chars, e.g. openssl rand -hex 16>

docker compose -f docker-compose.cbgpu.yml up --build -d   # app only, behind your own HTTPS proxy
# or: docker compose -f docker-compose.web.yml up --build -d  # app + Caddy with automatic TLS
```

Local, without Docker:

```sh
pnpm install --ignore-scripts && pnpm exec vite build
cargo build --release -p kakaotalk-web
KAKAOTALK_WEB_COOKIE_INSECURE=1 \
KAKAOTALK_WEB_ACCESS_KEY=<16+ chars> \
KAKAOTALK_WEB_AGENT_TOKEN=<24+ chars> \
./target/release/kakaotalk-web
```

| Variable | Default | Meaning |
|---|---|---|
| `KAKAOTALK_WEB_ACCESS_KEY` | required, 16+ chars | Key needed to open the site |
| `KAKAOTALK_WEB_AGENT_TOKEN` | unset (agent slots and the agent API are off) | Enables `agent-*` slots and `/agent/v1/*` (24+ chars) |
| `KAKAOTALK_WEB_BIND` | `127.0.0.1:8080` | Listen address |
| `KAKAOTALK_WEB_DATA_DIR` | `data` | Sessions, device ids, saved logins |
| `KAKAOTALK_WEB_DIST` | `frontend/dist` | Built web app |
| `KAKAOTALK_WEB_CLIENT_VERSION` | `26.10.0` | Client version sent to Kakao; raise it on "Client version is too low" |
| `KAKAOTALK_WEB_DEVICE_NAME`, `KAKAOTALK_WEB_LOCALE` | host name, system locale | Device name and locale shown to Kakao |
| `KAKAOTALK_WEB_COOKIE_INSECURE` | unset | Allow the cookie over plain HTTP (local testing only) |

## Connect an agent

1. **Sign in once.** In the browser the agent uses, open

   ```
   https://<host>/?key=<access key>&slot=agent-main&agent=<agent token>#/main/chat
   ```

   and sign in to KakaoTalk (approve the new device on your phone if asked). Type the Kakao password yourself;
   the agent does not need it.
2. **Reuse it.** The login token is saved on the server, so the session survives restarts. From then on the
   agent only opens

   ```
   https://<host>/?slot=agent-main&agent=<agent token>#/main/chat
   ```

   (the browser cookie lasts 180 days; `slot` and `agent` are remembered per tab, so include them in every new tab).
   A second account can use another slot, e.g. `agent-work`.

### Page hooks for browser agents

Use these instead of CSS classes:

| Element | Selector |
|---|---|
| Chat list item | `[data-testid=channel-item]` with `data-channel-id`, `data-unread`, `aria-label` = chat name |
| Open a chat | click an item, or go to `#/main/chat/<channel-id>` |
| Message group | `[data-testid=message-group]` (`aria-label` = sender) |
| Message | `[data-testid=message]` with `data-log-id`, `data-sender-id`, `data-sent-at`, `data-mine` |
| Text input | `[data-testid=message-input]` (Enter sends) |
| Send / attach / logout | `[data-testid=send-button]`, `[data-testid=attach-button]`, `[data-testid=logout-button]` (Settings tab) |

Incoming messages are marked as read while a chat is open and the tab is visible.

### JSON API (no browser needed)

Authenticate with `Authorization: Bearer <agent token>`.

- `GET /agent/v1/sessions` lists the agent slots (`slot`, `loggedIn`, `connected`).
- `POST /agent/v1/call` with `{"slot":"agent-main","plugin":"client","cmd":"channel_list","args":{}}`.

Allowed commands: `client|channel_list`, `client|load_channel`, `client|channel_load_chat`,
`client|channel_send_text`, `client|normal_channel_read_chat`, `api|me_profile`. Login, logout and settings are
not reachable through the API. Sending is limited to 20 messages per minute per slot, and each call is written to
the server log (command, slot and chat id; never message text).

## Risks

- **Unofficial client.** It may violate Kakao's terms, and the account can be restricted or suspended. Use a
  secondary account first. Repeated logins and failed attempts make this worse: logins are capped at 6 per
  10 minutes per slot.
- **Stored login.** To keep agents signed in, the Kakao access token is written to `data/` (mode `0600`) and removed
  on logout. The Kakao password is never stored. Anyone who can read the server or the agent token can use the account.
- **Agents can send messages.** There is no approval step; sending is free within the rate limit. Message text is written
  by other people and can contain prompt injection. Treat it as data and keep the agent's other tools minimal.
- **Keep the access key and agent token secret**, rotate them if they leak, and serve the site over HTTPS only.
- The saved token is not refreshed automatically; when Kakao expires it, sign in again in that slot.

## Status

Working (checked against Kakao): sign-in with new-device approval, chat list, reading and sending text, read receipts,
profile, friends, images/files/emoticons received.

Experimental / not verified: sending images and files (the media-upload flow is implemented from public protocol notes and
may be rejected by Kakao), emoticon rendering for some types.

Not supported: open chats, voice/video calls, desktop notifications.

## Credits and license

Derived from [KiwiTalk](https://github.com/KiwiTalk/KiwiTalk) (Tauri + Rust + Solid.js). The upstream `headless-talk`,
`talk-loco-client` and `talk-api-internal` crates are reused with changes; the desktop shell is replaced by the gateway.
Apache-2.0, see `LICENSE-APACHE`. Not affiliated with or endorsed by Kakao.
