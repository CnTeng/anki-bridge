# onedict-server

A single-binary Rust service hosting the official Anki sync protocol (`/sync`, `/msync`), a REST API (`/v1/*`), and an embedded Web UI on one HTTP listener. Desktop Anki, AnkiDroid, and AnkiMobile sync natively while OneDict connects via browser SSO and reads/writes the same account collection over REST.

## Quick start

Requires Rust, Node.js (for building `web/`), a C compiler, Git, `pkg-config`, and `protoc` (set `PROTOC_BINARY` if not on `PATH`).

```sh
cd web && npm install && npm run build && cd ..
mkdir -p data
cp examples/config.json data/config.json
chmod 600 data/config.json
# Fill in your OIDC issuer, client_id, client_secret, and public_url
cargo run -- --data-dir ./data
```

Options:

- `--data-dir <DIR>` (default `data`, env `ONEDICT_SERVER_DATA_DIR`)
- `--config <FILE>` (default `<data-dir>/config.json`)

Ctrl-C or `SIGTERM` drains in-flight requests and closes collections cleanly.

## Authentication & storage

All accounts are authenticated via any standard OpenID Connect provider (with PKCE and callback `https://<your-host>/v1/auth/oidc/callback`) and bound automatically by `email` on first sign-in. No local passwords or `users.json` exist.

- **Web UI**: sign in via SSO to manage decks, view/rotate your native Anki `sync_key`, and manage API keys / connected OneDict devices.
- **Native Anki clients**: enter your server URL, email, and `sync_key` (password) under Self-hosted Sync Server.
- **OneDict**: enter the server URL and click Connect to authorize in the browser and receive a dedicated API key automatically.

Storage layout:

```text
data/
  config.json
  onedict.db
  collections/
    <storage_id>/
      collection.anki2
      media.db
      media/
```

## Local development & tests

```sh
# Preview embedded UI with built-in Dev SSO on http://127.0.0.1:8766
cd web && npm install && npm run build && cd ..
cargo run --example dev_preview

# Live UI development with Vite HMR (in two terminals)
PUBLIC_URL=http://localhost:5173 cargo run --example dev_preview
cd web && npm run dev

# Run all workspace & E2E tests
cargo test --workspace
```

## NixOS module

Defaults to listening on Linux abstract Unix socket `@onedict-server` (zero ports, zero socket files; reverse proxy in Caddy via `reverse_proxy unix/@onedict-server`).

```nix
{
  imports = [ inputs.onedict-server.nixosModules.default ];
  services.onedict-server = {
    enable = true;
    settings.oidc = {
      issuer = "https://id.example.com";
      public_url = "https://anki.example.com";
      client_id_file = config.sops.secrets."onedict-server/oidc_client_id".path;
      client_secret_file = config.sops.secrets."onedict-server/oidc_client_secret".path;
    };
  };
}
```
