# anki-bridge

A headless Rust service hosting the official Anki sync protocol (`/sync`, `/msync`) and a REST API (`/v1/*`) on a single HTTP listener. Desktop Anki, AnkiDroid, and AnkiMobile sync natively while other applications (such as OneDict) read and write the same account collection over REST.

## Quick start

Requires Rust, a C compiler, Git, `pkg-config`, and `protoc` (set `PROTOC_BINARY` if not on `PATH`).

```sh
cargo build --locked
mkdir -p data
cp examples/config.json data/config.json
cp examples/users.json data/users.json
# Replace OIDC settings, subjects, and random 64-hex sync keys (`openssl rand -hex 32`)
chmod 600 data/config.json data/users.json
cargo run --locked -- --data-dir ./data
```

Options:

- `--data-dir <DIR>` (default `data`, env `ANKI_BRIDGE_DATA_DIR`)
- `--config <FILE>` (default `<data-dir>/config.json`; defaults to `{"listen":"127.0.0.1:8766"}` if omitted)

Ctrl-C or `SIGTERM` drains in-flight requests and closes collections cleanly.

## Accounts and Pocket ID login

Accounts are provisioned statically in `<data-dir>/users.json` and loaded at startup (edit and restart to add/remove accounts or rotate keys):

```json
{
  "alice": {
    "sync_key": "64_RANDOM_HEX_CHARACTERS",
    "oidc": {
      "issuer": "https://id.example.com",
      "subject": "POCKET_ID_USER_ID"
    }
  }
}
```

- **Token-only mode**: omit `oidc` from `config.json` and `users.json`. Use `Authorization: Bearer <sync_key>` for REST, and enter `username` + `<sync_key>` (in the password field) in native Anki clients.
- **Pocket ID mode**: create a confidential OIDC client with PKCE and callback `https://<your-host>/v1/auth/oidc/callback`, configure `oidc` in `config.json` (HTTPS required except on loopback), and open `/v1/auth/oidc` in a browser. The callback returns `{"username","token","token_type":"Bearer"}` in a non-cacheable JSON response.

Storage layout:

```text
data/
  config.json
  users.json
  collections/
    <user>/
      collection.anki2
      media.db
      media/
```

## REST API

See [docs/api.md](docs/api.md) for the full REST endpoint reference, request/response schemas, and error codes.

## Workspace layout

| Crate                       | Responsibility                                                                    |
| --------------------------- | --------------------------------------------------------------------------------- |
| `crates/anki-bridge-core`   | Typed Anki collection operations and shared API errors                            |
| `crates/anki-bridge-server` | Static accounts, collection locking, native sync protocol, and server media store |
| `crates/anki-bridge-api`    | Axum REST routes, Bearer auth, and Pocket ID OIDC login                           |
| `crates/anki-bridge`        | Executable: CLI, JSON configuration, startup, and graceful shutdown               |

## Development

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace
```

When upgrading the Anki SDK tag in `Cargo.toml`, run `cargo update --workspace` and update the source hash in `nix/package.nix`.

## NixOS module

```nix
{
  imports = [ inputs.anki-bridge.nixosModules.default ];
  services.anki-bridge = {
    enable = true;
    settings.listen = "127.0.0.1:8766";
  };
}
```

Provision `/var/lib/anki-bridge/users.json` readable by the service before starting.
